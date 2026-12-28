//! What the container is told to run, as text for its `sh`: nothing here does I/O.
//!
//! A command may take longer than an alarm, and an isolate may be lost under it. So the commands
//! of one effect run **apart**, in a session of their own, and leave what came of them in
//! [`SLOT`]. The host asks after them with the same [`RUN`] it began them with: found under way,
//! they are waited for, and once ended they are read and the slot is emptied.
//!
//! There is one slot. Whatever is asked of the container next ends what an isolate since lost
//! had left running there ([`SETTLE`]).

use pigeon_media_transcode::{File, Ran, WORK};
use sha2::{Digest, Sha256};

/// Where the commands under way keep their state: beside [`WORK`], which a run empties.
pub const SLOT: &str = "/tmp/run";
/// The most of a command's `stdout` that is answered: its start.
pub const STDOUT_MAX: usize = 1024 * 1024;
/// The most of its `stderr`: its end.
pub const STDERR_MAX: usize = 16 * 1024;

/// Ends what runs apart, and empties the slot.
const SETTLE: &str = r#"
settle() {
  p=$(cat /tmp/run/pid 2>/dev/null) && [ -n "$p" ] && {
    kill -s KILL -- "-$p" 2>/dev/null
    n=0
    while [ $n -lt 40 ] && kill -0 "-$p" 2>/dev/null; do sleep 0.05; n=$((n + 1)); done
  }
  rm -rf /tmp/run
}
"#;

/// `sh -c <this> sh <id> <wait, in tenths of a second>`, with [`Go::text`] on `stdin`.
const RUN: &str = r#"
umask 022
if [ "$(cat /tmp/run/id 2>/dev/null)" != "$1" ]; then
  settle
  mkdir -p /tmp/run && cat > /tmp/run/go || exit 1
  setsid sh /tmp/run/go </dev/null >/dev/null 2>&1 &
  echo $! > /tmp/run/pid
  echo "$1" > /tmp/run/id
fi
p=$(cat /tmp/run/pid)
alive() {
  s=$(sed 's/.*) //' "/proc/$p/stat" 2>/dev/null)
  [ -n "$s" ] && [ "${s%% *}" != Z ]
}
n=0
while [ ! -e /tmp/run/end ] && alive && [ $n -lt "$2" ]; do sleep 0.1; n=$((n + 1)); done
if [ ! -e /tmp/run/end ]; then
  if alive; then echo running; exit 0; fi
  # It may have ended between the two looks.
  [ -e /tmp/run/end ] || { settle; echo gone; exit 0; }
fi
wait "$p" 2>/dev/null
echo ended
i=0
while [ -e /tmp/run/$i.x ]; do
  echo "$(cat /tmp/run/$i.x) $(head -c 1048576 /tmp/run/$i.o | wc -c) $(tail -c 16384 /tmp/run/$i.e | wc -c)"
  head -c 1048576 /tmp/run/$i.o
  tail -c 16384 /tmp/run/$i.e
  i=$((i + 1))
done
rm -rf /tmp/run
"#;

/// `sh -c <this> sh <path> <fresh>`, with the object's bytes on `stdin`: how many it wrote.
const PUT: &str = r#"
umask 022
settle
[ "$2" = 1 ] && rm -rf /tmp/work
mkdir -p "$(dirname "$1")" && cat > "$1" && stat -c %s "$1"
"#;

fn script(body: &str) -> String {
    format!("{SETTLE}{body}")
}

/// The command that begins, or asks after, the commands `id` names, waiting for them up to
/// `wait_ms`.
pub fn run_command(id: &str, wait_ms: u64) -> Vec<String> {
    let tenths = (wait_ms / 100).to_string();
    ["sh", "-c", &script(RUN), "sh", id, &tenths]
        .map(str::to_owned)
        .to_vec()
}

/// The command that writes its `stdin` to `path`, answering how many bytes there are.
pub fn put_command(path: &str, fresh: bool) -> Vec<String> {
    [
        "sh",
        "-c",
        &script(PUT),
        "sh",
        path,
        if fresh { "1" } else { "0" },
    ]
    .map(str::to_owned)
    .to_vec()
}

/// The command that gives `length` bytes of `path` from `offset`; the whole file when neither.
pub fn take_command(path: &str, part: Option<(u64, u64)>) -> Vec<String> {
    let Some((offset, length)) = part else {
        return vec!["cat".into(), path.into()];
    };
    vec![
        "dd".into(),
        format!("if={path}"),
        "bs=1M".into(),
        format!("skip={offset}"),
        format!("count={length}"),
        "iflag=fullblock,skip_bytes,count_bytes".into(),
        "status=none".into(),
    ]
}

/// The commands of one effect.
#[derive(Clone, Copy, Debug)]
pub struct Go<'a> {
    pub files: &'a [File],
    pub commands: &'a [Vec<String>],
    pub limit_ms: u64,
    pub fresh: bool,
}

/// A word for `sh`, whatever it holds.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

impl Go<'_> {
    /// The commands' id: the same for the same effect, asked again.
    pub fn id(&self) -> String {
        hex::encode(Sha256::digest(self.text().as_bytes()))
    }

    /// The script that runs them, one after the other, up to the first that does not end with 0.
    /// One the time runs out on, or before, ends with `-`.
    pub fn text(&self) -> String {
        let mut s = String::from("cd /tmp\numask 022\n");
        if self.fresh {
            s.push_str(&format!("rm -rf {WORK}\n"));
        }
        s.push_str(&format!("mkdir -p {WORK}\n"));
        for f in self.files {
            s.push_str(&format!(
                "printf %s {} > {}\n",
                quoted(&f.text),
                quoted(&f.path)
            ));
        }
        s.push_str(&format!(
            "end=$(($(date +%s) + {}))\n",
            self.limit_ms.div_ceil(1000).max(1)
        ));
        s.push_str(
            r#"run() {
  n=$1; shift
  left=$((end - $(date +%s)))
  c=-
  : > /tmp/run/$n.o; : > /tmp/run/$n.e
  if [ $left -gt 0 ]; then
    timeout --foreground -k 10 $left "$@" > /tmp/run/$n.o 2> /tmp/run/$n.e < /dev/null
    c=$?
    if [ $c -eq 124 ] || { [ $c -eq 137 ] && [ $(date +%s) -ge $end ]; }; then c=-; fi
  fi
  echo $c > /tmp/run/$n.x
  [ "$c" = 0 ]
}
"#,
        );
        for (n, c) in self.commands.iter().enumerate() {
            let words: Vec<String> = c.iter().map(|w| quoted(w)).collect();
            if n > 0 {
                s.push_str(" &&\n");
            }
            s.push_str(&format!("run {n} {}", words.join(" ")));
        }
        s.push_str("\n: > /tmp/run/end\n");
        s
    }
}

/// What [`run_command`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// Still under way: ask again.
    Running,
    /// It ended without a word, and the slot is empty: something killed it.
    Gone,
    Ended(Vec<Ran>),
}

/// Reads what [`run_command`] answered.
pub fn found(stdout: &[u8]) -> Result<Found, String> {
    fn line(b: &[u8]) -> Option<(&str, &[u8])> {
        let at = b.iter().position(|c| *c == b'\n')?;
        Some((std::str::from_utf8(&b[..at]).ok()?, &b[at + 1..]))
    }
    let garbled = || "the container's answer does not read".to_owned();
    let (word, mut rest) = line(stdout).ok_or_else(garbled)?;
    match word {
        "running" => return Ok(Found::Running),
        "gone" => return Ok(Found::Gone),
        "ended" => {}
        _ => return Err(garbled()),
    }
    let mut out = Vec::new();
    while !rest.is_empty() {
        let (head, body) = line(rest).ok_or_else(garbled)?;
        let words: Vec<&str> = head.split_whitespace().collect();
        let [code, o, e] = words[..] else {
            return Err(garbled());
        };
        let (o, e): (usize, usize) = o.parse().ok().zip(e.parse().ok()).ok_or_else(garbled)?;
        let end = o
            .checked_add(e)
            .filter(|n| *n <= body.len())
            .ok_or_else(garbled)?;
        out.push(Ran {
            exit: match code {
                "-" => None,
                c => Some(c.parse().map_err(|_| garbled())?),
            },
            stdout: String::from_utf8_lossy(&body[..o]).into_owned(),
            stderr: String::from_utf8_lossy(&body[o..end]).into_owned(),
        });
        rest = &body[end..];
    }
    Ok(Found::Ended(out))
}

/// These run the scripts with this machine's own `sh`, one test at a time: the slot is one.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::io::Write as _;
    use std::process::{Command, Stdio};
    use std::sync::{Mutex, MutexGuard, PoisonError};
    use std::time::Instant;

    use super::*;

    static ONE: Mutex<()> = Mutex::new(());

    fn alone() -> MutexGuard<'static, ()> {
        let g = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        exec(&put_command("/tmp/work/x", true), b"");
        g
    }

    fn exec(c: &[String], stdin: &[u8]) -> Vec<u8> {
        let mut p = Command::new(&c[0])
            .args(&c[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // A script that is only asked after does not read it.
        let _ = p.stdin.take().unwrap().write_all(stdin);
        p.wait_with_output().unwrap().stdout
    }

    fn words(c: &[&str]) -> Vec<String> {
        c.iter().map(|w| (*w).to_owned()).collect()
    }

    fn go(commands: &[Vec<String>], limit_ms: u64) -> Go<'_> {
        Go {
            files: &[],
            commands,
            limit_ms,
            fresh: false,
        }
    }

    fn ask(g: &Go<'_>, wait_ms: u64) -> Found {
        found(&exec(&run_command(&g.id(), wait_ms), g.text().as_bytes())).unwrap()
    }

    fn ended(f: Found) -> Vec<Ran> {
        match f {
            Found::Ended(r) => r,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn commands_run_in_order_up_to_the_first_that_fails() {
        let _one = alone();
        let c = [
            words(&["printf", "%s|%s", "it's", "$HOME `x` \"\n"]),
            words(&["sh", "-c", "echo no >&2; exit 3"]),
            words(&["echo", "never"]),
        ];
        let r = ended(ask(&go(&c, 10_000), 5_000));
        assert_eq!(r.len(), 2, "{r:?}");
        assert_eq!(
            (r[0].exit, r[0].stdout.as_str()),
            (Some(0), "it's|$HOME `x` \"\n")
        );
        assert_eq!((r[1].exit, r[1].stderr.as_str()), (Some(3), "no\n"));
        assert!(!std::path::Path::new(SLOT).exists(), "the slot is empty");
    }

    #[test]
    fn files_are_written_first_and_a_fresh_run_empties_the_folder() {
        let _one = alone();
        let files = [File {
            path: format!("{WORK}/list.txt"),
            text: "file 'a.ts'\n%s\\n".into(),
        }];
        let c = [words(&["ls", WORK]), words(&["cat", "/tmp/work/list.txt"])];
        let g = Go {
            files: &files,
            commands: &c,
            limit_ms: 10_000,
            fresh: true,
        };
        let r = ended(ask(&g, 5_000));
        assert_eq!(r[0].stdout, "list.txt\n", "what was there is gone");
        assert_eq!(r[1].stdout, files[0].text);
        assert_ne!(g.id(), Go { fresh: false, ..g }.id());
    }

    #[test]
    fn a_long_command_goes_on_apart_and_is_found_again() {
        let _one = alone();
        let c = [words(&[
            "sh",
            "-c",
            "echo x >> /tmp/work/times; sleep 1; echo done",
        ])];
        let g = go(&c, 10_000);
        assert_eq!(ask(&g, 0), Found::Running);
        assert_eq!(ask(&g, 100), Found::Running);
        assert_eq!(ended(ask(&g, 5_000))[0].stdout, "done\n");
        assert_eq!(
            std::fs::read_to_string("/tmp/work/times").unwrap(),
            "x\n",
            "ran once"
        );
        // Read once, the same commands are run anew.
        assert_eq!(ask(&g, 0), Found::Running);
        ended(ask(&g, 5_000));
        assert_eq!(
            std::fs::read_to_string("/tmp/work/times").unwrap(),
            "x\nx\n"
        );
    }

    #[test]
    fn one_past_its_time_has_no_exit_code() {
        let _one = alone();
        let c = [words(&["sleep", "30"]), words(&["echo", "never"])];
        let began = Instant::now();
        let r = ended(ask(&go(&c, 1_000), 8_000));
        assert_eq!((r.len(), r[0].exit), (1, None));
        assert!(began.elapsed().as_secs() < 6);
    }

    #[test]
    fn whatever_is_asked_next_ends_what_was_left_running() {
        let _one = alone();
        let c = [words(&["sh", "-c", "sleep 2; echo late > /tmp/work/late"])];
        assert_eq!(ask(&go(&c, 10_000), 0), Found::Running);
        let said = exec(&put_command("/tmp/work/source", false), b"bytes");
        assert_eq!(said, b"5\n");
        std::thread::sleep(std::time::Duration::from_millis(2500));
        assert!(!std::path::Path::new("/tmp/work/late").exists());
        assert_eq!(
            exec(&take_command("/tmp/work/source", Some((1, 3))), b""),
            b"yte"
        );
        assert_eq!(exec(&take_command("/tmp/work/source", None), b""), b"bytes");
    }

    #[test]
    fn commands_killed_from_outside_are_said_to_be_gone() {
        let _one = alone();
        let c = [words(&["sleep", "30"])];
        let g = go(&c, 60_000);
        assert_eq!(ask(&g, 0), Found::Running);
        let pid = std::fs::read_to_string("/tmp/run/pid").unwrap();
        exec(
            &words(&["sh", "-c", &format!("kill -s KILL -- -{}", pid.trim())]),
            b"",
        );
        assert_eq!(ask(&g, 2_000), Found::Gone);
        assert_eq!(ask(&g, 0), Found::Running, "asked again, it is begun again");
    }

    #[test]
    fn long_output_is_cut_to_its_bounds() {
        let _one = alone();
        let c = [words(&[
            "sh",
            "-c",
            "head -c 2000000 /dev/zero | tr '\\0' a; { head -c 20000 /dev/zero | tr '\\0' b; echo end; } >&2",
        ])];
        let r = ended(ask(&go(&c, 10_000), 5_000));
        assert_eq!(
            (r[0].stdout.len(), r[0].stderr.len()),
            (STDOUT_MAX, STDERR_MAX)
        );
        assert!(r[0].stderr.ends_with("bend\n"));
    }

    #[test]
    fn a_garbled_answer_is_an_error() {
        for b in [&b""[..], b"what\n", b"ended\n0 5 0\nab", b"ended\n0 x 0\n"] {
            assert!(found(b).is_err(), "{b:?}");
        }
        assert_eq!(found(b"ended\n").unwrap(), Found::Ended(Vec::new()));
    }
}
