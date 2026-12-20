//! Generate only test content, via a bounded pipe. The production path has no FFmpeg dependency.
use crate::{FRAMES, Result};
use aether_crypto::LockedBytes;
use std::{
    io::{Read, Write},
    ops::Range,
    process::{Command, Stdio},
};

pub struct Fixture {
    pub encoded: LockedBytes,
    pub units: Vec<Range<usize>>,
    pub len: usize,
}
impl Fixture {
    pub fn generate() -> Result<Self> {
        let mut encoded = LockedBytes::new(2 * 1024 * 1024)?;
        let mut child = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=1920x1080:rate=120",
                "-frames:v",
                &FRAMES.to_string(),
                "-threads",
                "4",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-b:v",
                "7M",
                "-maxrate",
                "9M",
                "-bufsize",
                "1M",
                "-x264-params",
                "aud=1:keyint=120:scenecut=0:repeat-headers=1:bframes=0",
                "-f",
                "h264",
                "pipe:1",
            ])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut pipe = child.stdout.take().ok_or("missing fixture pipe")?;
        let mut len = 0;
        while len < encoded.len() {
            let read = pipe.read(&mut encoded[len..])?;
            if read == 0 {
                break;
            }
            len += read;
        }
        drop(pipe);
        if !child.wait()?.success() || len == encoded.len() {
            return Err("fixture generation failed or exceeded 2 MiB".into());
        }
        let units = ranges(&encoded[..len])?;
        Ok(Self {
            encoded,
            units,
            len,
        })
    }
}

fn ranges(data: &[u8]) -> Result<Vec<Range<usize>>> {
    // Annex B access-unit delimiter NAL inserted by x264 for every picture.
    let mut starts: Vec<usize> = data
        .windows(5)
        .enumerate()
        .filter_map(|(i, window)| (window == [0, 0, 0, 1, 9]).then_some(i))
        .collect();
    if starts.len() != FRAMES || starts.first() != Some(&0) {
        return Err("unexpected access unit count".into());
    }
    starts.push(data.len());
    Ok(starts.windows(2).map(|pair| pair[0]..pair[1]).collect())
}

pub fn decode(data: &[u8]) -> Result<()> {
    let mut child = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-f",
            "h264",
            "-count_frames",
            "-show_entries",
            "stream=width,height,nb_read_frames,time_base:frame=duration",
            "-of",
            "default=noprint_wrappers=1",
            "pipe:0",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let write = child
        .stdin
        .take()
        .ok_or("missing decoder pipe")?
        .write_all(data);
    let output = child.wait_with_output()?;
    write?;
    let fields = std::str::from_utf8(&output.stdout)?;
    // r_frame_rate may describe the 240 Hz H.264 field clock. Check each
    // decoded picture duration against the stream's rational time base instead.
    let (num, den) = fields
        .lines()
        .find_map(|l| l.strip_prefix("time_base="))
        .and_then(|v| v.split_once('/'))
        .ok_or("missing decoder time base")?;
    let (num, den) = (num.parse::<u64>()?, den.parse::<u64>()?);
    let mut pictures = 0;
    for value in fields.lines().filter_map(|l| l.strip_prefix("duration=")) {
        if num == 0
            || den == 0
            || value
                .parse::<u64>()?
                .checked_mul(num)
                .and_then(|d| d.checked_mul(120))
                != Some(den)
        {
            return Err("decoded picture duration differs from 1/120 s".into());
        }
        pictures += 1;
    }
    if pictures != FRAMES {
        return Err("missing decoded picture timestamps".into());
    }
    if !output.status.success()
        || !output.stderr.is_empty()
        || ![
            "width=1920",
            "height=1080",
            &format!("nb_read_frames={FRAMES}"),
        ]
        .iter()
        .all(|wanted| fields.lines().any(|line| line == *wanted))
    {
        return Err(format!("failed H.264 decode or unexpected stream format {fields}").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn must_have_all_access_units() {
        let mut data = [0, 0, 0, 1, 9, 16, 3].repeat(FRAMES);
        assert!(ranges(&data).is_ok());
        data[4] = 7;
        assert!(ranges(&data).is_err());
    }
}
