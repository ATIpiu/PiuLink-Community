use std::collections::BTreeSet;

fn other_devices<'a>(topology: &[Vec<&'a str>], selected: &str) -> BTreeSet<&'a str> {
    topology
        .iter()
        .filter(|group| group.contains(&selected))
        .flatten()
        .copied()
        .filter(|&id| id != selected)
        .collect()
}

fn prepare<'a>(
    mode: &str,
    requested: &'a str,
    primary: &BTreeSet<&'a str>,
    mut topology: Vec<Vec<&'a str>>,
) -> (Vec<Vec<&'a str>>, &'a str, BTreeSet<&'a str>) {
    let target = if requested.is_empty() {
        *primary.first().expect("initial state contains a primary device")
    } else {
        requested
    };
    match mode {
        "verify" => {}
        "only" if requested.is_empty() => topology = vec![primary.iter().copied().collect()],
        "only" => topology = vec![vec![target]],
        "active" | "primary" => {
            if !topology.iter().any(|group| group.contains(&target)) {
                topology.push(vec![target]);
            }
        }
        _ => panic!("unknown test preparation"),
    }
    let additional = other_devices(&topology, target);
    (topology, target, additional)
}

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [mode, requested, primary, topology] = args.as_slice() else {
        panic!("expected preparation, target, primary devices and topology");
    };
    let defaults = primary.split(',').collect();
    let topology = topology
        .split('/')
        .map(|group| group.split(',').collect())
        .collect();
    let (topology, target, additional) = prepare(mode, requested, &defaults, topology);
    print!("{target}|{}", additional.into_iter().collect::<Vec<_>>().join(","));
    for group in topology {
        print!("|{}", group.join(","));
    }
    println!();
}
