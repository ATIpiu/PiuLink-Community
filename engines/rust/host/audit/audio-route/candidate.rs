mod engine_config;
mod audio_format;
mod display_remap;
mod audio_route {
    include!("audio_route.rs");

    pub fn compare(args: &[String]) {
        let current = if args[1] == "-" { "" } else { &args[1] };
        let mut devices = vec![["configured", "Speakers", "speaker", "Physical"].map(str::to_owned)];
        if args[3] == "1" {
            devices.push(["virtual", "Speakers (Steam)", "speaker", "Steam Streaming Speakers"].map(str::to_owned));
        }
        let route = Route {
            local_playback: args[4] == "1",
            continuous: false,
            sinks: AudioSinks { physical: (args[2] != "-").then(|| args[2].clone()), virtual_sink: None },
        };
        println!("sink={}", route.select(&devices, current).unwrap().0);
    }
}
fn main() {
    let args: Vec<_> = std::env::args().collect();
    audio_route::compare(&args);
    for bytes in audio_format::candidates(args[5].parse().unwrap(), args[6].parse().unwrap()) {
        println!("{}", hex::encode(bytes));
    }
}
