// Compile directly with rustc to exercise the production implementation.
#[path = "../../src/colorspace.rs"]
mod colorspace;

fn main() {
    let args: Vec<i32> = std::env::args()
        .skip(1)
        .filter_map(|s| s.parse().ok())
        .collect();
    let [csc, dynamic_range, hdr_display] = args.as_slice() else {
        std::process::exit(2)
    };
    let c = colorspace::Colorspace::from_client(*csc, *dynamic_range, *hdr_display != 0);
    let av = c.codec();
    println!(
        "{} {} {} {} {} {} {} {} {}",
        c.standard as u8,
        c.full_range as u8,
        c.bit_depth,
        c.is_hdr() as u8,
        av.primaries,
        av.transfer,
        av.matrix,
        av.range,
        av.swscale
    );
    for unorm in [false, true] {
        for v in c.vectors(unorm) {
            print!("{} ", v.to_bits());
        }
        println!();
    }
}
