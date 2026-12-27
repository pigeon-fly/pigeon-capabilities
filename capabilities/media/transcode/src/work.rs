//! The file in hand: what is known and made of it so far. What it needs next follows from that
//! alone, so a lost container or isolate only takes away what was in it.

use pigeon_content_renditions::{Blob, Outcome as Result_, RecipeRef, Record, Verified, record_id};
use pigeon_content_renditions::{links_prefix, rendition_key};
use pigeon_kit::Problems;
use pigeon_media::recipe::VideoRecipe;
use pigeon_media::{Frame, Keep, Make, Measured, Picture, Piece, Probe, Recipe};
use pigeon_media::{choose, frame, pieces, verify, worth};
use pigeon_media_ffmpeg as ffmpeg;
use pigeon_media_images as images;
use serde::{Deserialize, Serialize};

use crate::ask::{Ask, File, Kept, Ran, SOURCE_HOST, Text, WORK};

/// Pieces whose likeness to the source is measured, spread over the video.
pub const LOOKS: usize = 5;
/// The most a file may take of the container's 20 GB disk.
pub const DISK_BYTES: u64 = 18_000_000_000;
/// The prefix of the pieces of videos under way.
pub const PIECES: &str = "renditions/work/";
/// The prefix of what the tools told of each source.
pub const TOLD: &str = "renditions/told/";

const MINUTE: u64 = 60_000;

/// A file made in the container.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    pub size: u64,
    pub sha256: String,
    /// Whether the container has it now.
    pub here: bool,
    /// Whether the bucket has it.
    pub stored: bool,
}

/// The file in hand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    pub source: Blob,
    pub started_ms: i64,
    /// What a tool said of it, once probed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Probe>,
    /// The tool's whole answer, until it is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<String>,
    /// Whether the container has the source (a picture's).
    #[serde(default)]
    pub fetched: bool,
    /// Whether [`WORK`] was emptied for this file.
    #[serde(default)]
    pub fresh: bool,
    /// Whether the bucket was asked for pieces an earlier run made.
    #[serde(default)]
    pub looked: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pieces: Vec<Made>,
    /// Whether the container has the sound.
    #[serde(default)]
    pub track: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Made>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<Verified>,
    #[serde(default)]
    pub recorded: bool,
    /// Times the container was lost with it in hand.
    #[serde(default)]
    pub lost: u32,
    /// Times in a row a tool did not go through.
    #[serde(default)]
    pub tries: u32,
}

/// What a file needs next.
#[derive(Debug)]
pub enum Need {
    Ask(Ask),
    /// It gets no recipe.
    Keep(Keep),
    /// Nothing more: made, or passed through.
    Finished,
}

/// Why a file in hand is given up on.
#[derive(Debug, PartialEq, Eq)]
pub enum Trouble {
    /// A tool did not go through: it may, tried again.
    Tool(String),
    /// It cannot.
    File(String),
    /// The host's answer makes no sense.
    Answer(String),
}

/// A video's plan.
struct Plan<'a> {
    picture: &'a Picture,
    frame: Frame,
    pieces: Vec<Piece>,
    recipe: VideoRecipe,
}

fn at(name: &str) -> String {
    format!("{WORK}/{name}")
}

fn piece_path(index: usize) -> String {
    at(&format!("{index:05}.ts"))
}

fn output_path(recipe: &Recipe) -> String {
    at(match recipe.make {
        Make::Video(_) => "out.mp4",
        Make::Sound(_) => "out.ogg",
        Make::Picture(_) => "out.webp",
    })
}

/// The two commands [`measured`] reads.
fn measure(path: &str) -> [Vec<String>; 2] {
    [
        ["sha256sum", path].map(str::to_owned).to_vec(),
        ["stat", "-c", "%s", path].map(str::to_owned).to_vec(),
    ]
}

fn measured(results: &[Ran]) -> Result<Made, Trouble> {
    let [.., sum, size] = results else {
        return Err(Trouble::Answer("too few results".into()));
    };
    let sha256 = sum.stdout.split_whitespace().next().unwrap_or_default();
    match size.stdout.trim().parse() {
        Ok(size) if pigeon_content::valid_sha256(sha256) => Ok(Made {
            size,
            sha256: sha256.to_owned(),
            here: true,
            stored: false,
        }),
        _ => Err(Trouble::Answer(
            "a file's size or SHA-256 does not read".into(),
        )),
    }
}

fn said(problems: &Problems) -> String {
    let all: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
    all.join("; ")
}

fn cannot(problems: Problems) -> Trouble {
    Trouble::File(said(&problems))
}

/// The recipe as a record names it.
pub fn recipe_ref(r: &Recipe) -> Result<RecipeRef, Problems> {
    Ok(RecipeRef {
        name: r.name.clone(),
        version: r.version,
        digest: r.digest()?.to_string(),
    })
}

impl Work {
    pub fn new(source: Blob, now_ms: i64) -> Self {
        Work {
            source,
            started_ms: now_ms,
            probe: None,
            told: None,
            fetched: false,
            fresh: false,
            looked: false,
            pieces: Vec::new(),
            track: false,
            output: None,
            verified: None,
            recorded: false,
            lost: 0,
            tries: 0,
        }
    }

    fn is_picture(&self) -> bool {
        self.source.mime.starts_with("image/")
    }

    /// Where a tool reads the source: its copy, for a picture; else the bucket, by ranges.
    fn place(&self) -> String {
        if self.is_picture() {
            at("source")
        } else {
            format!("http://{SOURCE_HOST}/{}", self.source.sha256)
        }
    }

    /// The time a command may take that reads the whole source, or makes or decodes all of it.
    fn whole_ms(&self) -> u64 {
        let length = self.probe.as_ref().and_then(|p| p.duration_ms);
        10 * MINUTE + self.source.size / 4_000 + length.unwrap_or(0) / 2
    }

    fn recipe(&self) -> Result<Recipe, Trouble> {
        let probe = self.probe.as_ref();
        let probe = probe.ok_or_else(|| Trouble::Answer("not probed".into()))?;
        match choose(probe).map_err(cannot)? {
            Ok(r) => Ok(r),
            Err(_) => Err(Trouble::Answer("no recipe".into())),
        }
    }

    fn plan(&self, recipe: &Recipe) -> Result<Option<Plan<'_>>, Trouble> {
        let Make::Video(r) = &recipe.make else {
            return Ok(None);
        };
        let probe = self.probe.as_ref();
        let (Some(picture), Some(length)) = (
            probe.and_then(|p| p.picture.as_ref()),
            probe.and_then(|p| p.duration_ms),
        ) else {
            return Err(Trouble::File("it does not tell how long it is".into()));
        };
        let frame = frame(picture, r);
        Ok(Some(Plan {
            picture,
            pieces: pieces(length, &frame, r),
            frame,
            recipe: r.clone(),
        }))
    }

    /// The prefix its pieces are kept under. The source, the recipe and the image make it, so
    /// pieces found there are the ones this run would make.
    fn pieces_prefix(&self, recipe: &Recipe, image: &str) -> Result<String, Trouble> {
        let r = recipe_ref(recipe).map_err(cannot)?;
        Ok(format!(
            "{PIECES}{}/",
            record_id(&self.source.sha256, &r, image)
        ))
    }

    /// The container is gone: so is every file in it.
    pub fn lose(&mut self) {
        self.lost += 1;
        self.fetched = false;
        self.fresh = false;
        self.track = false;
        self.pieces.truncate(
            self.pieces
                .iter()
                .position(|p| !p.stored)
                .unwrap_or(self.pieces.len()),
        );
        for p in &mut self.pieces {
            p.here = false;
        }
        if self.output.as_ref().is_some_and(|o| !o.stored) {
            self.output = None;
            self.verified = None;
        }
    }

    fn run(&self, commands: Vec<Vec<String>>, limit_ms: u64) -> Need {
        Need::Ask(Ask::Run {
            files: vec![],
            commands,
            limit_ms,
            fresh: !self.fresh,
        })
    }

    fn fetch(&self) -> Result<Need, Trouble> {
        if self.source.size > DISK_BYTES / 2 {
            return Err(Trouble::File("too large for the container's disk".into()));
        }
        Ok(Need::Ask(Ask::Fetch {
            sha256: self.source.sha256.clone(),
            size: self.source.size,
            to: self.place(),
            fresh: !self.fresh,
        }))
    }

    /// What it needs next, given all it has.
    pub fn next(&self, image: &str, run: &str) -> Result<Need, Trouble> {
        let from = self.place();
        let Some(probe) = &self.probe else {
            if !self.is_picture() {
                let c = ffmpeg::probe_command(&from).map_err(cannot)?;
                return Ok(self.run(vec![c], 10 * MINUTE));
            }
            if !self.fetched {
                return self.fetch();
            }
            let c = images::header_command(&from).map_err(cannot)?;
            return Ok(self.run(vec![c], 5 * MINUTE));
        };
        if let Some(text) = &self.told {
            let sha = &self.source.sha256;
            return Ok(Need::Ask(Ask::Tell(Text {
                key: format!("{TOLD}{}/{sha}.txt", &sha[..2]),
                text: text.clone(),
            })));
        }
        let recipe = match choose(probe).map_err(cannot)? {
            Ok(r) => r,
            Err(k) => return Ok(Need::Keep(k)),
        };
        let plan = self.plan(&recipe)?;
        let Some(output) = &self.output else {
            return match &plan {
                Some(plan) => self.next_of_video(plan, &recipe, image),
                None => self.make(&recipe),
            };
        };
        let kept = worth(probe, output.size);
        if kept && self.verified.is_none() {
            return self.check(&recipe, plan.as_ref());
        }
        if kept && !output.stored {
            return Ok(Need::Ask(Ask::Store {
                path: output_path(&recipe),
                key: rendition_key(&output.sha256).map_err(cannot)?,
                size: output.size,
                sha256: output.sha256.clone(),
                mime: recipe.mime().to_owned(),
            }));
        }
        if !self.recorded {
            let record = self
                .record(&recipe, output, kept, image, run)
                .map_err(cannot)?;
            return Ok(Need::Ask(Ask::Record {
                key: record.key().map_err(cannot)?,
                text: record.text().map_err(cannot)?,
                row: record.row(),
            }));
        }
        if self.pieces.iter().any(|p| p.stored) {
            return Ok(Need::Ask(Ask::Drop {
                prefix: self.pieces_prefix(&recipe, image)?,
            }));
        }
        Ok(Need::Finished)
    }

    fn next_of_video(&self, plan: &Plan, recipe: &Recipe, image: &str) -> Result<Need, Trouble> {
        let from = self.place();
        let many = plan.pieces.len() > 1;
        let prefix = self.pieces_prefix(recipe, image)?;
        if many && !self.looked {
            return Ok(Need::Ask(Ask::ListWork { prefix }));
        }
        if many && let Some((i, p)) = self.pieces.iter().enumerate().find(|(_, p)| !p.stored) {
            return Ok(Need::Ask(Ask::Store {
                path: piece_path(i),
                key: format!("{prefix}{i:05}.ts"),
                size: p.size,
                sha256: p.sha256.clone(),
                mime: "video/mp2t".into(),
            }));
        }
        if let Some(piece) = plan.pieces.get(self.pieces.len()) {
            let to = piece_path(self.pieces.len());
            let mut commands = vec![
                ffmpeg::piece_command(&from, plan.picture, &plan.frame, piece, &plan.recipe, &to)
                    .map_err(cannot)?,
            ];
            commands.extend(measure(&to));
            return Ok(self.run(commands, 60 * MINUTE));
        }
        let bytes: u64 = self.pieces.iter().map(|p| p.size).sum();
        if bytes.saturating_mul(2) > DISK_BYTES {
            return Err(Trouble::File("too large for the container's disk".into()));
        }
        if let Some((i, p)) = self.pieces.iter().enumerate().find(|(_, p)| !p.here) {
            return Ok(Need::Ask(Ask::Load {
                key: format!("{prefix}{i:05}.ts"),
                path: piece_path(i),
                size: p.size,
                fresh: !self.fresh,
            }));
        }
        let sound = self.probe.as_ref().is_some_and(|p| p.sound.is_some());
        let track = at("sound.m4a");
        if sound && !self.track {
            let c = ffmpeg::track_command(&from, &plan.recipe, &track).map_err(cannot)?;
            return Ok(self.run(vec![c], self.whole_ms()));
        }
        let (list, to) = (at("list.txt"), output_path(recipe));
        // Only the last ones can be empty: the sound outlasts the picture.
        let paths: Vec<String> = (0..self.shown()).map(piece_path).collect();
        let mut commands = vec![
            ffmpeg::join_command(&list, sound.then_some(track.as_str()), &to).map_err(cannot)?,
        ];
        commands.extend(measure(&to));
        Ok(Need::Ask(Ask::Run {
            files: vec![File {
                path: list,
                text: ffmpeg::join_list(&paths).map_err(cannot)?,
            }],
            commands,
            limit_ms: self.whole_ms(),
            fresh: false,
        }))
    }

    /// How many pieces show something.
    fn shown(&self) -> usize {
        self.pieces.iter().take_while(|p| p.size > 0).count()
    }

    /// Makes a sound's or a picture's rendition, in one go.
    fn make(&self, recipe: &Recipe) -> Result<Need, Trouble> {
        let (from, to) = (self.place(), output_path(recipe));
        let mut commands = match &recipe.make {
            Make::Sound(r) => vec![ffmpeg::sound_command(&from, r, &to).map_err(cannot)?],
            Make::Picture(_) if !self.fetched => return self.fetch(),
            Make::Picture(r) => vec![
                images::shrink_command(&from, r, &to).map_err(cannot)?,
                images::reference_command(&from, r, &at("reference.png")).map_err(cannot)?,
            ],
            Make::Video(_) => return Err(Trouble::Answer("a video with no plan".into())),
        };
        commands.extend(measure(&to));
        Ok(self.run(commands, self.whole_ms()))
    }

    /// Probes the output, sets it against the source, then decodes it whole.
    fn check(&self, recipe: &Recipe, plan: Option<&Plan>) -> Result<Need, Trouble> {
        let out = output_path(recipe);
        let commands = match (&recipe.make, plan) {
            (Make::Picture(_), _) => vec![
                images::header_command(&out),
                ffmpeg::compare_pictures_command(&at("reference.png"), &out),
            ],
            (_, Some(plan)) => {
                let shown = self.shown();
                let looks = shown.min(LOOKS);
                let mut c = vec![ffmpeg::probe_command(&out)];
                for n in 0..looks {
                    // The first, the last, and those evenly between.
                    let i = if looks == 1 {
                        0
                    } else {
                        n * (shown - 1) / (looks - 1)
                    };
                    if let Some(piece) = plan.pieces.get(i) {
                        c.push(ffmpeg::compare_piece_command(
                            &self.place(),
                            &out,
                            plan.picture,
                            &plan.frame,
                            piece,
                            &plan.recipe,
                        ));
                    }
                }
                c.push(ffmpeg::decode_command(&out));
                c
            }
            _ => vec![ffmpeg::probe_command(&out), ffmpeg::decode_command(&out)],
        };
        let commands: Result<Vec<_>, Problems> = commands.into_iter().collect();
        Ok(self.run(commands.map_err(cannot)?, self.whole_ms()))
    }

    fn record(
        &self,
        recipe: &Recipe,
        output: &Made,
        kept: bool,
        image: &str,
        run: &str,
    ) -> Result<Record, Problems> {
        let result = match &self.verified {
            Some(verified) if kept => Result_::Rendered {
                output: Blob {
                    sha256: output.sha256.clone(),
                    size: output.size,
                    mime: recipe.mime().to_owned(),
                },
                verified: verified.clone(),
            },
            _ => Result_::Passthrough {
                tried_size: output.size,
            },
        };
        Record::new(self.source.clone(), recipe_ref(recipe)?, image, result, run)
    }

    /// Takes the pieces an earlier run left, up to the first that is missing.
    pub fn found(&mut self, prefix: &str, objects: &[Kept]) {
        self.looked = true;
        for i in self.pieces.len().. {
            let key = format!("{prefix}{i:05}.ts");
            let Some((o, sha256)) = objects
                .iter()
                .find(|o| o.key == key)
                .and_then(|o| Some((o, o.sha256.clone()?)))
            else {
                break;
            };
            self.pieces.push(Made {
                size: o.size,
                sha256,
                here: false,
                stored: true,
            });
        }
    }

    /// Takes what the commands of the last [`Ask::Run`] said.
    pub fn ran(&mut self, commands: &[Vec<String>], results: &[Ran]) -> Result<(), Trouble> {
        if results.is_empty() || results.len() > commands.len() {
            return Err(Trouble::Answer(
                "not one result for each command begun".into(),
            ));
        }
        let decode = results.len() == commands.len()
            && self.output.is_some()
            && !self.is_picture()
            && results.last().is_some_and(|r| r.exit != Some(0));
        let ok = results.iter().all(|r| r.exit == Some(0));
        if !decode && !(ok && results.len() == commands.len()) {
            let last = results.last().cloned().unwrap_or_default();
            let tool = commands[results.len() - 1]
                .first()
                .cloned()
                .unwrap_or_default();
            let line = last.stderr.lines().rev().find(|l| !l.trim().is_empty());
            let line: String = line
                .unwrap_or("no reason given")
                .chars()
                .take(300)
                .collect();
            return Err(Trouble::Tool(match last.exit {
                Some(n) => format!("{tool} ended with {n}: {line}"),
                None => format!("{tool} took too long"),
            }));
        }
        self.fresh = true;
        let Some(probe) = &self.probe else {
            return self.probed(&results[0].stdout);
        };
        let recipe = self.recipe()?;
        if let Some(output) = &self.output {
            let made = self.read_output(&recipe, output.size, &results[0].stdout)?;
            let compared = if self.is_picture() {
                &results[1..]
            } else {
                &results[1..results.len() - 1]
            };
            let mut similarity = None;
            for r in compared {
                let s = ffmpeg::read_likeness(&r.stderr).map_err(cannot)?;
                similarity = Some(similarity.map_or(s, |least: u16| least.min(s)));
            }
            let decoded = self.is_picture()
                || (!decode && results.last().is_some_and(|r| r.stderr.trim().is_empty()));
            let m = Measured {
                decoded,
                similarity,
            };
            let duration_delta_ms = verify(probe, &recipe, &made, &m).map_err(cannot)?;
            self.verified = Some(Verified {
                decoded,
                duration_delta_ms,
                similarity,
            });
            return Ok(());
        }
        let Some(plan) = self.plan(&recipe)? else {
            return self.made(measured(results)?);
        };
        if self.pieces.len() < plan.pieces.len() {
            let piece = measured(results)?;
            match self.pieces.last() {
                None if piece.size == 0 => {
                    return Err(Trouble::File("its picture could not be read".into()));
                }
                Some(last) if last.size == 0 && piece.size > 0 => {
                    return Err(Trouble::File(
                        "a part of its picture could not be read".into(),
                    ));
                }
                _ => self.pieces.push(piece),
            }
        } else if commands.len() == 1 {
            self.track = true;
        } else {
            return self.made(measured(results)?);
        }
        Ok(())
    }

    fn made(&mut self, output: Made) -> Result<(), Trouble> {
        if output.size == 0 {
            return Err(Trouble::File("nothing was made of it".into()));
        }
        self.output = Some(output);
        Ok(())
    }

    fn probed(&mut self, answer: &str) -> Result<(), Trouble> {
        let (mime, size) = (self.source.mime.as_str(), self.source.size);
        let probe = if self.is_picture() {
            images::read(mime, size, answer)
        } else {
            let kind = if mime.starts_with("audio/") {
                pigeon_content::Kind::Audio
            } else {
                pigeon_content::Kind::Video
            };
            ffmpeg::read(kind, mime, size, answer)
        };
        self.probe = Some(probe.map_err(cannot)?);
        self.told = Some(answer.to_owned());
        Ok(())
    }

    fn read_output(&self, recipe: &Recipe, size: u64, answer: &str) -> Result<Probe, Trouble> {
        let mime = recipe.mime();
        match recipe.make {
            Make::Picture(_) => images::read(mime, size, answer),
            Make::Sound(_) => ffmpeg::read(pigeon_content::Kind::Audio, mime, size, answer),
            Make::Video(_) => ffmpeg::read(pigeon_content::Kind::Video, mime, size, answer),
        }
        .map_err(cannot)
    }
}

/// Whether one of a source's records is of a recipe made now: it is never made again. A record
/// of a recipe since changed with no new version is refused.
pub fn held(source: &str, records: &[Text]) -> Result<Option<Record>, Problems> {
    links_prefix(source)?;
    let mut out = None;
    for t in records {
        let record = Record::read(&t.key, &t.text)?;
        for r in pigeon_media::recipe::all() {
            let r = recipe_ref(&r)?;
            if record.recipe.name == r.name && record.recipe.version == r.version {
                pigeon_content_renditions::next(&r, Some(&record))?;
                out = Some(record.clone());
            }
        }
    }
    Ok(out)
}
