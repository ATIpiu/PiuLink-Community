#[path = "../../src/video_control.rs"]
mod video_control;
#[path = "../../src/encoded_frame.rs"]
mod encoded_frame;
use anyhow::Result;
use std::{fs::File, io::BufReader};
fn main() -> Result<()> {
    let name = std::env::args().nth(1).unwrap();
    let mut meta = BufReader::new(File::open(format!("fixtures/{name}.stats"))?);
    let mut bytes = File::open(format!("fixtures/{name}.raw"))?;
    while let Some(frame) =
        encoded_frame::EncodedFrame::read(&mut meta, &mut bytes, 4 * 1024 * 1024)?
    {
        let hash = frame.data.iter().fold(14695981039346656037u64, |h, byte| {
            (h ^ u64::from(*byte)).wrapping_mul(1099511628211)
        });
        println!("{} {} {}", frame.key as u8, frame.data.len(), hash);
    }
    Ok(())
}
