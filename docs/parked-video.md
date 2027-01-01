# CarPlay video while parked (in development)

iPhones can play video on the car's screen while it is parked. The iPhone does not send the picture: it hands over a
link and commands, and the radio fetches and plays the video itself, through the iPhone's internet connection.

**State: the iPhone's side only.** The video is fetched and split into H.264 frames and AAC packets, which are then
counted. Nothing is shown or heard. It has been tested on a computer against stand-ins for the iPhone and its proxy,
**never on the radio or with an iPhone**.

**Offered on every start, but nothing is ever shown.** The software cannot tell yet whether the car is moving, so
`video_allowed` (`video/gate.rs`), the one place that decides, refuses every output that puts a picture on the screen.
That needs a lock that refuses video while the car moves **and when the speed is not known**.

If two wireless connections in a row get the offer and do not last 30 seconds, video is no longer offered until
wireless restarts (Settings, or the next start), so a dislike of it cannot keep CarPlay from working.

## Trying it

1. Parked, wireless CarPlay connected. An SD card in the radio collects the logs.
2. Open a plain `http://` MP4 (H.264 with AAC) in Safari on the iPhone, start it, tap AirPlay and choose the car.
   Safari may change the address to `https://`, which is refused (below).
3. Let it play for a minute, pause, continue, jump, stop. The screen shows no video. Then read `wcp-translate.txt`.

| Line in `wcp-translate.txt` (after `video:`) | Meaning |
|---|---|
| `the iPhone proposed it: enabled in the session SETUP` | The iPhone knows the feature and wants it |
| `the iPhone's proxy is known` | The way to the internet is there |
| `settings stream set up`, `video stream set up` | The iPhone accepted the offer |
| `new video over http, from 0 s`, `play` | A video was handed over |
| `MP4, 60 s, H.264 1280x720 profile 100 level 31, AAC 48000 Hz 2 ch` | Its index was read |
| `stopped, after … read … KiB in … request(s) at … KiB/s, waited for the network … time(s); counted only, nothing shown: … frames …` | The end. Waiting once at the start and once per jump is normal |
| `CarPlay did not last on the last connections …` | The offer was switched off as described above |

No addresses, links, keys or logins are logged.

## What is refused

- Protected video (FairPlay or any other DRM): an error goes to the iPhone at once.
- `https` links. They need a second TLS layer to the web site with its certificate checked. That needs a TLS library,
  and a set clock, which the radio does not have. Nothing is fetched unchecked instead.
- HLS (`.m3u8`), fragmented MP4, HEVC, more than 1920x1088, an index above 4 MiB, a sample above 2 MiB.
- Sound that is not AAC-LC: the picture alone is played.
- Any connection other than through the iPhone's own proxy.

Most video on the web is `https` and HLS, so this plays little of it yet.

## How it works

```
iPhone                                         wcpd (translate/video/)
SETUP (session), features has videoPlayback -> reply gains enabledFeatures ["videoPlayback"]
GET /info                                   -> reply gains videoPlaybackInfo
POST /command setProxyParameters            -> kept in RAM
SETUP stream 130 "settings"                 -> port; encrypted TCP; every sync gets a rply       (settings.rs)
SETUP stream 130 "video", "overlay"         -> streamID
POST /command insertPlayQueueItem, setRate, seek, stop, playbackInfo, ...
                                            -> 200; the answers go over the event channel with X-Apple-StreamID
proxy: TCP, TLS 1.3 with the iPhone's key   <- CONNECT host:port, GET with Range          (tls13.rs, fetch.rs)
                                               MP4 index, samples in file order           (mp4.rs, play.rs)
                                               frames and packets to `Output`             (out.rs)
```

One video at a time: *none* -> insert -> *loading* -> index read -> *paused* or *playing* -> end, stop or error -> *none*.
A new video, a TEARDOWN and the end of the connection stop the one before. `gate.rs` is asked
at every new video and every second while one is open.

The rest of the translator is touched in four places: `Conn::handle` in `mod.rs` (requests pass `Rx::before` and
`Rx::after`), `end_session`, the event channel's loop in `events.rs`, and the owner of a request in `touchfast.rs`.
Type 130 streams never reach the radio's own server. When video is not offered there is no `Rx`, and nothing is changed or read.

The normal CarPlay picture and sound go on as they are. An output that shows video has to decide who has the screen and
the speakers, and must decode: `Unit::ahead_us` says how long to hold each frame (up to about 3 s).

## Cost

- Flash: `wcpd` grows by about 135 KiB (about 73 KiB compressed; portable build without the assembly).
- Memory: the video's index (at most 4 MiB, most are below 1 MiB), one sample (at most 2 MiB), small network buffers.
- CPU, estimated and not measured: AES-256-GCM in software, about 5 % of the core for a 4 Mbit/s video, plus the copying.
  The player runs at a lower priority than CarPlay. Its reading speed is limited to what the video needs.
