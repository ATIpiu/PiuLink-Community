mod nvprefs {
    mod drs {
        #[derive(Clone, Copy)]
        pub(crate) struct Setting {
            pub(crate) value: u32,
            pub(crate) local: bool,
        }
    }

    #[path = "__POWER__"]
    mod power;
    #[path = "__GLOBAL__"]
    mod global_policy;
    #[path = "__UNDO__"]
    mod undo;

    pub fn compare(args: &[String]) -> String {
        let enabled = args[1] == "1";
        let current = match args[2].as_str() {
            "missing" => None,
            "local" | "inherited" => Some(drs::Setting {
                value: args[3].parse().unwrap(),
                local: args[2] == "local",
            }),
            _ => panic!("unexpected fixture state"),
        };
        if args[0] == "global" {
            return match global_policy::global_change(enabled, current) {
                Some(record) => {
                    let previous = record.undo_value.map_or_else(|| "none".into(), |v| v.to_string());
                    format!("Set:{}:{previous}", record.our_value)
                }
                None => "Keep".into(),
            };
        }
        if args[0] == "power" {
            return match power::preferred_power(enabled, current) {
                power::PowerAction::Keep => "Keep".into(),
                power::PowerAction::Set => format!("Set:{}", power::PREFER_MAX),
                power::PowerAction::Remove => "Remove".into(),
            };
        }
        let swapchain = enabled.then(|| undo::OpenGlUndo {
            our_value: 1,
            undo_value: (args[4] != "none").then(|| args[4].parse().unwrap()),
        });
        let fixture = undo::UndoData { opengl_swapchain: swapchain };
        let fixture = undo::UndoData::parse(&serde_json::to_vec(&fixture).unwrap()).unwrap();
        let plan = fixture.opengl_swapchain.map(|record| record.plan(current));
        match plan {
            None | Some(undo::RestorePlan::Keep) => "Keep".into(),
            Some(undo::RestorePlan::Set(value)) => format!("Set:{value}"),
            Some(undo::RestorePlan::Remove) => "Remove".into(),
        }
    }
}

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    println!("{}", nvprefs::compare(&args));
}
