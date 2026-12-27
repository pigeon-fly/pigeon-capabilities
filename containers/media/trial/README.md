# The media container's trial

A throwaway Worker that runs `containers/media` on Cloudflare and measures what a local run
cannot show. It makes its own test video, and touches no space, bucket or Worker but its own,
all named `pigeon-container-trial`. Pigeon does not use it.

Needs Docker running, Node, a login (`npx wrangler login`) and the Workers Paid plan.

```sh
./trial.sh up        # builds and uploads the image, deploys, starts the steps
./trial.sh results   # JSON; done when "done" is true
./trial.sh down      # deletes the files, the Worker and the bucket
```

Only the holder of the key in `.trial` can start or read it. The results hold no address, key or
account name.

| Step | What it answers |
|---|---|
| `start` | How long a container takes to run its first command |
| `no_internet` | Whether it can reach anything but the Worker |
| `make_source` | A 6 GB video made and moved to R2: the speed out of `exec` |
| `probe`, `pieces` | Whether `Range` reaches the Worker through the outbound handler; how long 30 s of 4K takes |
| `same_again` | Whether the same piece gives the same bytes |
| `copy_speed` | The handler's own speed, with no encoding |
| `images_and_audio` | WebP and Opus, each twice |
| `tool_killed` | Whether an upload cut short is kept as if it were whole |
| `killed` | What the object sees when its container dies, and that the piece can be done again |
| `object_restarts` | Whether the container works on while its Durable Object restarts |

A tool's exit does not say its output is stored: ffmpeg ends before its `PUT` is answered. The
Worker waits for its own record of the put, and so must the transcoder.
