use crate::codec_support::CodecSupport;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Nvenc,
    QuickSync,
    AmdVce,
    MediaFoundation,
    Software,
}

impl Backend {
    pub const ORDER: [Self; 5] = [
        Self::Nvenc,
        Self::QuickSync,
        Self::AmdVce,
        Self::MediaFoundation,
        Self::Software,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Nvenc => "nvenc",
            Self::QuickSync => "quicksync",
            Self::AmdVce => "amdvce",
            Self::MediaFoundation => "mediafoundation",
            Self::Software => "software",
        }
    }
}

#[derive(Default, Clone, Copy)]
pub struct Probe {
    pub avc: bool,
    pub hevc: i32,
    pub av1: i32,
    pub yuv444: [bool; 3],
    pub yuv444_10: [bool; 3],
    pub invalidate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub backend: Backend,
    pub support: CodecSupport,
}

pub fn select(
    preferred: Option<&str>,
    hevc: i32,
    av1: i32,
    mut probe: impl FnMut(Backend) -> Probe,
) -> Option<Selection> {
    let mut cached = [None; Backend::ORDER.len()];
    let mut test = |(index, backend): (usize, Backend)| {
        (
            *cached[index].get_or_insert_with(|| probe(backend)),
            backend,
        )
    };
    let order = Backend::ORDER.into_iter().enumerate();
    let explicit = order
        .clone()
        .find(|(_, backend)| Some(backend.name()) == preferred)
        .map(&mut test)
        .filter(|(caps, _)| caps.avc);
    let selected = explicit
        .or_else(|| {
            if hevc < 2 && av1 < 2 {
                return None;
            }
            order.clone().map(&mut test).find(|(caps, _)| {
                caps.avc && (hevc < 2 || caps.hevc >= hevc) && (av1 < 2 || caps.av1 >= av1)
            })
        })
        .or_else(|| order.map(test).find(|(caps, _)| caps.avc));
    let (caps, backend) = selected?;
    let mode = |requested: i32, available: i32| {
        if requested == 0 || (requested >= 2 && requested > available) {
            available.max(1)
        } else {
            requested
        }
    };
    let hevc = mode(hevc, caps.hevc);
    let av1 = mode(av1, caps.av1);
    Some(Selection {
        backend,
        support: CodecSupport {
            hevc,
            av1,
            yuv444: [
                caps.yuv444[0],
                caps.yuv444[1] && (hevc < 3 || caps.yuv444_10[1]),
                caps.yuv444[2] && (av1 < 3 || caps.yuv444_10[2]),
            ],
            invalidate: caps.invalidate,
        },
    })
}
