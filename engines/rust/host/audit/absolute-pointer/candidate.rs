#[path = "../../src/pointer_geometry.rs"]
mod pointer_geometry;

fn main() {
    let v: Vec<i32> = std::env::args()
        .skip(1)
        .map(|s| s.parse().unwrap())
        .collect();
    let port = pointer_geometry::Viewport {
        origin: [v[0], v[1]],
        display: [v[2], v[3]],
        desktop: [v[4], v[5]],
        video: [v[6] as u32, v[7] as u32],
    };
    match port.absolute([v[8], v[9]], [v[10], v[11]]) {
        Some([x, y]) => println!("{x} {y}"),
        None => println!("ignored"),
    }
}
