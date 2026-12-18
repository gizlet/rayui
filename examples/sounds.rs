//! Writes every interface sound as a 16-bit stereo WAV file, to listen to
//! them without running an app: `cargo run --example sounds -- DIR`.

use rayui::platform::sound::{samples, Sfx, CHANNELS, RATE};

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "sounds".into());
    std::fs::create_dir_all(&dir).expect("make the directory");
    for sfx in Sfx::ALL {
        let path = format!("{dir}/{}.wav", sfx.name());
        std::fs::write(&path, wav(&samples(sfx))).expect("write the sound");
        println!("{path}");
    }
}

/// Interleaved 16-bit stereo `samples` as a WAV file.
fn wav(samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let block = CHANNELS as u16 * 2;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend(b"RIFF");
    out.extend((36 + data).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend((CHANNELS as u16).to_le_bytes());
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * u32::from(block)).to_le_bytes());
    out.extend(block.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(data.to_le_bytes());
    for v in samples {
        out.extend(v.to_le_bytes());
    }
    out
}
