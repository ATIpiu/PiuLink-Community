mod display_path_selection;
use display_path_selection::{select, Candidate};

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [groups, paths] = args.as_slice() else {
        panic!("expected topology groups and CCD paths");
    };

    let candidates: Vec<_> = paths
        .split(';')
        .filter(|row| !row.is_empty())
        .enumerate()
        .filter_map(|(index, row)| {
            let fields: Vec<_> = row.split(',').collect();
            let [id, interface, high, low, source, active, available] = fields.as_slice() else {
                panic!("malformed CCD fixture");
            };
            (*available == "1" && !id.is_empty() && !interface.is_empty()).then(|| Candidate {
                device: id,
                interface,
                adapter: [low.parse().unwrap(), high.parse::<i32>().unwrap() as u32],
                source: source.parse().unwrap(),
                active: *active == "1",
                index,
            })
        })
        .collect();
    if let Some(index) = groups.strip_prefix("probe:") {
        let word = (index.parse::<u32>().unwrap() << 16) | 0x5678;
        let allowed = display_path_selection::allow_encoder_probing(&candidates, |_| {
            display_path_selection::source_mode_available(word, |i| i == 0)
        });
        println!("{}", u8::from(allowed));
        return;
    }
    let groups: Vec<_> = groups.split('/').filter(|group| !group.is_empty())
        .map(|group| group.split(',').collect()).collect();
    match select(&groups, &candidates) {
        Err(_) => println!("rejected"),
        Ok(selected) => {
            print!("selected");
            for choice in selected {
                let (source, target) = choice.mode_words();
                print!(" {}:{source}:{target}:1", choice.index);
            }
            println!();
        }
    }
}
