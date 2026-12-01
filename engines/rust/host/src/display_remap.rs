use anyhow::{ensure, Context, Result};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct RefreshRate {
    pub numerator: u32,
    pub denominator: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModeChange {
    pub resolution: Option<[u32; 2]>,
    pub refresh_rate: Option<RefreshRate>,
}

#[derive(Clone, Copy)]
enum Kind {
    Mixed,
    Resolution,
    RefreshRate,
}

impl Kind {
    fn select(automatic_resolution: bool, automatic_refresh: bool) -> Option<Self> {
        match (automatic_resolution, automatic_refresh) {
            (true, true) => Some(Self::Mixed),
            (true, false) => Some(Self::Resolution),
            (false, true) => Some(Self::RefreshRate),
            (false, false) => None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Mixed => "mixed",
            Self::Resolution => "resolution_only",
            Self::RefreshRate => "refresh_rate_only",
        }
    }

    fn maps_resolution(self) -> bool {
        matches!(self, Self::Mixed | Self::Resolution)
    }

    fn maps_refresh(self) -> bool {
        matches!(self, Self::Mixed | Self::RefreshRate)
    }
}

pub struct Remapping {
    kind: Kind,
    entries: Vec<Value>,
}

impl Remapping {
    pub fn resolve_launch(&self, mode: Option<&str>, sops: bool) -> Result<Option<ModeChange>> {
        let mut fields = mode.unwrap_or("0x0x0").split('x');
        let mut requested = [0; 3];
        for field in &mut requested {
            *field = unsigned(fields.next().context("missing launch display mode field")?)?;
        }
        ensure!(
            fields.next().is_none(),
            "unexpected launch display mode field"
        );
        self.resolve(requested, sops)
    }

    pub fn read(
        json: &str,
        automatic_resolution: bool,
        automatic_refresh: bool,
    ) -> Result<Option<Self>> {
        let Some(kind) = Kind::select(automatic_resolution, automatic_refresh) else {
            return Ok(None);
        };
        let mut data: Value =
            serde_json::from_str(json).context("invalid dd_mode_remapping JSON")?;
        let groups = data
            .as_object_mut()
            .context("dd_mode_remapping must be an object")?;
        let Some(group) = groups.remove(kind.key()) else {
            return Ok(None);
        };
        let Value::Array(entries) = group else {
            anyhow::bail!("dd_mode_remapping.{} must be a list", kind.key());
        };
        Ok(Some(Self { kind, entries }))
    }

    pub fn resolve(&self, requested: [u32; 3], sops: bool) -> Result<Option<ModeChange>> {
        let [width, height, fps] = requested;
        for (index, entry) in self.entries.iter().enumerate() {
            let rule = Rule::parse(entry, self.kind).with_context(|| {
                format!(
                    "invalid display mapping {} row {}",
                    self.kind.key(),
                    index + 1
                )
            })?;
            if !sops && (rule.requested_resolution.is_some() || rule.output.resolution.is_some()) {
                continue;
            }
            if rule
                .requested_resolution
                .is_some_and(|resolution| resolution != [width, height])
                || rule.requested_fps.is_some_and(|value| value != fps)
            {
                continue;
            }
            return Ok(Some(rule.output));
        }
        Ok(None)
    }
}

#[derive(Default)]
struct Rule {
    requested_resolution: Option<[u32; 2]>,
    requested_fps: Option<u32>,
    output: ModeChange,
}

impl Rule {
    fn parse(entry: &Value, kind: Kind) -> Result<Self> {
        let entry = entry
            .as_object()
            .context("expected a display mapping object")?;
        let field = |key| -> Result<String> {
            Ok(match entry.get(key) {
                None => String::new(),
                Some(Value::String(value)) => value.clone(),
                // Boost property_tree reads JSON scalar numbers as text.
                Some(Value::Number(value)) => value.to_string(),
                Some(_) => anyhow::bail!("invalid {key}"),
            })
        };
        let mut rule = Self::default();
        if kind.maps_resolution() {
            rule.requested_resolution = resolution(&field("requested_resolution")?)?;
            rule.output.resolution = resolution(&field("final_resolution")?)?;
        }
        if kind.maps_refresh() {
            rule.requested_fps =
                refresh_rate(&field("requested_fps")?, false)?.map(|rate| rate.numerator);
            rule.output.refresh_rate = refresh_rate(&field("final_refresh_rate")?, true)?;
        }
        ensure!(
            rule.output != ModeChange::default(),
            "display mapping has no final value"
        );
        Ok(rule)
    }
}

fn unsigned(digits: &str) -> Result<u32> {
    ensure!(
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()),
        "expected decimal digits"
    );
    Ok(digits.parse()?)
}

fn resolution(text: &str) -> Result<Option<[u32; 2]>> {
    let text = text.trim_matches(|c: char| c.is_ascii_whitespace());
    if text.is_empty() {
        return Ok(None);
    }
    let (width, height) = text
        .split_once('x')
        .context("expected a WIDTHxHEIGHT resolution")?;
    Ok(Some([unsigned(width)?, unsigned(height)?]))
}

fn refresh_rate(text: &str, decimal: bool) -> Result<Option<RefreshRate>> {
    let text = text.trim_matches(|c: char| c.is_ascii_whitespace());
    if text.is_empty() {
        return Ok(None);
    }
    if let Some((whole, fraction)) = text.split_once('.') {
        ensure!(decimal, "requested FPS must be an integer");
        ensure!(
            !whole.is_empty()
                && whole.bytes().all(|b| b.is_ascii_digit())
                && !fraction.is_empty()
                && fraction.bytes().all(|b| b.is_ascii_digit()),
            "invalid fractional refresh rate"
        );
        let fraction = fraction.trim_end_matches('0');
        let denominator = 10u32
            .checked_pow(fraction.len().try_into()?)
            .context("refresh rate precision out of range")?;
        let digits = format!("{whole}{fraction}");
        let numerator = unsigned(&digits)?;
        return Ok(Some(RefreshRate {
            numerator,
            denominator,
        }));
    }
    Ok(Some(RefreshRate {
        numerator: unsigned(text)?,
        denominator: 1,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_only_the_enabled_group_and_skips_resolution_without_sops() {
        let json = r#"{
            "mixed": [
                {"requested_resolution":"1920x1080","requested_fps":"60","final_resolution":"1600x900"},
                {"requested_fps":60,"final_refresh_rate":"59.9400"},
                {"final_resolution":"invalid"}
            ],
            "resolution_only":[{"final_resolution":"1280x720","final_refresh_rate":"invalid"}],
            "refresh_rate_only":[{"final_refresh_rate":"50","requested_resolution":"invalid"}]
        }"#;
        let mode = [1920, 1080, 60];
        let check = |r, f, sops| {
            Remapping::read(json, r, f)
                .unwrap()
                .unwrap()
                .resolve(mode, sops)
                .unwrap()
                .unwrap()
        };
        assert_eq!(check(true, true, true).resolution, Some([1600, 900]));
        assert_eq!(
            check(true, true, false).refresh_rate,
            Some(RefreshRate {
                numerator: 5994,
                denominator: 100
            })
        );
        assert_eq!(check(true, false, true).resolution, Some([1280, 720]));
        assert_eq!(
            check(false, true, false).refresh_rate.unwrap().numerator,
            50
        );
        assert!(Remapping::read(json, false, false).unwrap().is_none());
    }

    #[test]
    fn rejects_a_bad_earlier_rule_and_leaves_unmatched_modes_alone() {
        let parse = |json| Remapping::read(json, true, true).unwrap().unwrap();
        let mode = [1920, 1080, 60];
        assert_eq!(
            parse(r#"{"mixed":[{"requested_fps":"24","final_refresh_rate":"48"}]}"#)
                .resolve(mode, true)
                .unwrap(),
            None
        );
        for broken in [
            r#"{"mixed":[{"requested_fps":"30.0","final_refresh_rate":"90"},{"final_refresh_rate":"120"}]}"#,
            r#"{"mixed":[{},{"final_refresh_rate":"120"}]}"#,
            r#"{"mixed":[{"final_refresh_rate":"0.0000000001"}]}"#,
        ] {
            assert!(parse(broken).resolve(mode, false).is_err());
        }
    }
}
