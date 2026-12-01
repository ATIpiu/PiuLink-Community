use std::collections::BTreeMap;

const INTERVAL_MS: u64 = 5000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Generation {
    Original,
    Replacement,
}

impl Generation {
    fn name(self) -> char {
        match self {
            Self::Original => 'A',
            Self::Replacement => 'B',
        }
    }
}

struct ApplyRetry {
    pending: Option<(Generation, u64)>,
    capture_bound: bool,
}

impl ApplyRetry {
    fn attempt(
        &mut self,
        owner: Generation,
        finished_at: u64,
        apply: impl FnOnce(Generation) -> bool,
    ) {
        self.pending = apply(owner).then_some((owner, finished_at + INTERVAL_MS));
    }

    fn retry(&mut self, generation: Generation, now: u64, apply: impl FnOnce(Generation) -> bool) {
        if !self.capture_bound
            && self
                .pending
                .is_some_and(|(owner, deadline)| owner == generation && deadline <= now)
        {
            self.attempt(generation, now, apply);
        }
    }
}

struct Simulation<'a> {
    policy: ApplyRetry,
    first: std::str::Split<'a, char>,
    replacement: std::str::Split<'a, char>,
    timers: BTreeMap<u64, Generation>,
}

impl Simulation<'_> {
    fn attempt(&mut self, owner: Generation, now: u64, retry: bool) {
        let sequence = match owner {
            Generation::Original => &mut self.first,
            Generation::Replacement => &mut self.replacement,
        };
        let apply = |owner: Generation| {
            let result = sequence.next().expect("no fixture result for this apply");
            println!("{}:{result}", owner.name());
            // Only the pre-mutation access gate requests another attempt.
            result == "wait"
        };
        if retry {
            self.policy.retry(owner, now, apply);
        } else {
            self.policy.capture_bound = false;
            self.policy.attempt(owner, now, apply);
        }
        if let Some((owner, deadline)) = self.policy.pending {
            self.timers.insert(deadline, owner);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut simulation = Simulation {
        policy: ApplyRetry {
            pending: None,
            capture_bound: false,
        },
        first: args[0].split(','),
        replacement: args[1].split(','),
        timers: BTreeMap::new(),
    };
    let action = &args[2][..];
    simulation.attempt(Generation::Original, 0, false);
    match action {
        "disconnect" | "disconnect-delayed" | "shutdown" => {
            println!(
                "{}",
                if action.starts_with("disconnect") {
                    "disconnect"
                } else {
                    action
                }
            );
            simulation.policy.pending = None;
            println!("restore");
        }
        "replace" => {
            println!("replace");
            simulation.attempt(Generation::Replacement, 250, false);
        }
        "retained" | "bind" => {
            println!("{action}");
            simulation.policy.pending = None;
            simulation.policy.capture_bound = action == "bind";
        }
        "share" => println!("share"),
        "none" => {}
        _ => panic!("unknown fixture event"),
    }
    // Deliver stale timer wakes too, including A's timer while B is pending.
    while let Some((when, generation)) = simulation.timers.pop_first() {
        simulation.attempt(generation, when, true);
    }
    assert!(simulation.policy.pending.is_none());
    println!("idle");
}

#[cfg(test)]
mod tests {
    use super::{ApplyRetry, Generation::*};

    #[test]
    fn deadline_belongs_to_the_generation_that_requested_it() {
        let mut policy = ApplyRetry {
            pending: None,
            capture_bound: false,
        };
        policy.attempt(Original, 125, |_| true);
        policy.retry(Original, 5_124, |_| panic!("early retry"));
        policy.attempt(Replacement, 375, |_| true);
        policy.retry(Original, 5_125, |_| panic!("stale generation retried"));
        policy.retry(Replacement, 5_374, |_| panic!("replacement retried early"));
        policy.retry(Replacement, 5_375, |_| true);
        policy.retry(Replacement, 10_374, |_| panic!("second retry was early"));
        policy.retry(Replacement, 10_375, |_| false);
        assert!(policy.pending.is_none());
    }

    #[test]
    fn capture_binding_blocks_even_an_already_queued_wakeup() {
        let mut policy = ApplyRetry {
            pending: None,
            capture_bound: false,
        };
        policy.attempt(Original, 0, |_| true);
        policy.capture_bound = true;
        policy.retry(Original, 5_000, |_| {
            panic!("bound capture topology changed")
        });
    }
}
