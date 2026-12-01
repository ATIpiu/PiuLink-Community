mod image_rows;
use image_rows::ImageRows;
include!("updated.rs");

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [mode, count, qpc] = args.as_slice() {
        assert_eq!(mode, "update");
        println!(
            "{}",
            u8::from(desktop_updated(
                count.parse().unwrap(),
                qpc.parse().unwrap()
            ))
        );
        return;
    }
    let [width, height, format, steps] = args.as_slice() else {
        panic!("wrong fixture input");
    };
    let (width, height) = (
        width.parse::<u32>().unwrap(),
        height.parse::<u32>().unwrap(),
    );
    let bpp = if format == "2" { 8 } else { 4 };
    let rows = ImageRows::new(width, height, bpp).unwrap();
    print!("{width}x{height}");
    for step in steps.split(',') {
        let pitch = width as usize * bpp + step.parse::<usize>().unwrap();
        let input: Vec<u8> = (0..height as usize)
            .flat_map(|y| (0..pitch).map(move |x| (x + 31 * y + pitch) as u8))
            .collect();
        let mut packed = Vec::new();
        unsafe { rows.write_mapped(input.as_ptr(), pitch, &mut packed) }.unwrap();
        let checksum = packed.iter().fold(0u64, |sum, &v| {
            sum.wrapping_mul(31).wrapping_add(u64::from(v))
        });
        print!(" {checksum}");
    }
    println!();
}
