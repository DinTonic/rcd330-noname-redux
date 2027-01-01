//! Where the picture and sound go. The player hands over H.264 and AAC units as the file stores them, paced on the
//! playback clock; what becomes of them is the output's business. The only output so far counts them.

/// H.264 as the MP4 describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoConfig {
    pub width: u16,
    pub height: u16,
    /// The avcC record (SPS and PPS), as stored.
    pub avcc: Vec<u8>,
    /// Bytes of the length in front of each NAL unit (1, 2 or 4).
    pub nal_len: usize,
    /// The file has display times of its own (B-frames): decode order is not display order.
    pub reorders: bool,
}

/// AAC-LC.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioConfig {
    /// AudioSpecificConfig, as stored.
    pub asc: Vec<u8>,
    pub rate: u32,
    pub channels: u8,
}

/// One frame (length-prefixed NAL units) or one AAC packet (no ADTS header).
#[allow(dead_code)] // the times are for an output that shows the video
pub struct Unit<'a> {
    pub data: &'a [u8],
    pub dts_us: i64,
    pub pts_us: i64,
    pub key: bool,
    /// How far its display time is ahead of the playback clock now (up to about 3 s: the output holds it till then).
    pub ahead_us: i64,
}

/// Called from the player's thread only. An error ends the video. A call that waits holds the player back.
pub trait Output: Send {
    /// It puts a picture on the screen: gate.rs then wants to know the car's speed.
    fn shows(&self) -> bool {
        true
    }
    fn open(&mut self, video: &VideoConfig, audio: Option<&AudioConfig>) -> Result<(), String>;
    fn video(&mut self, u: &Unit) -> Result<(), String>;
    fn audio(&mut self, u: &Unit) -> Result<(), String>;
    fn paused(&mut self, _on: bool) {}
    /// A seek: drop what is queued; the next video unit is a key frame.
    fn flush(&mut self) {}
    /// Always called, whatever ended the video. Returns a few words for the log.
    fn close(&mut self) -> String;
}

/// Counts the units and shows nothing.
#[derive(Default)]
pub struct Count {
    frames: u64,
    keys: u64,
    video_bytes: u64,
    largest: usize,
    packets: u64,
    audio_bytes: u64,
}

impl Output for Count {
    fn shows(&self) -> bool {
        false
    }
    fn open(&mut self, _v: &VideoConfig, _a: Option<&AudioConfig>) -> Result<(), String> {
        Ok(())
    }
    fn video(&mut self, u: &Unit) -> Result<(), String> {
        self.frames += 1;
        self.keys += u.key as u64;
        self.video_bytes += u.data.len() as u64;
        self.largest = self.largest.max(u.data.len());
        Ok(())
    }
    fn audio(&mut self, u: &Unit) -> Result<(), String> {
        self.packets += 1;
        self.audio_bytes += u.data.len() as u64;
        Ok(())
    }
    fn close(&mut self) -> String {
        format!("counted only, nothing shown: {} frames ({} key, {} KiB, largest {} KiB), {} AAC packets ({} KiB)",
            self.frames, self.keys, self.video_bytes >> 10, self.largest >> 10, self.packets, self.audio_bytes >> 10)
    }
}
