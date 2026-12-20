//! Import a user-selected BlueStacks JSON control export for manual review.
//! Accept a ControlSchemes array or one scheme containing GameControls,
//! with optional Newtonsoft $values wrappers. Read only Tap or TapSpot targets and
//! one Dpad center. X and Y are percentages from the top left of the game.
//! Keyboard names are display labels. Script, combo, aim, repeat and other
//! behavior never runs. Unsupported, disabled and surplus controls count as
//! skipped. Schemes with no usable touch targets are omitted.
//!
//! Inputs are UTF-8 or BOM-tagged UTF-16. Opaque CFG formats are rejected.
//! The selected package is supplied by the PC, never taken from the export.
use aether_proto::profile::{Binding, Profile, valid_package};
use serde_json::Value;
use std::{borrow::Cow, io};

pub const MAX_BYTES: usize = 1_048_576;
const MAX_SCHEMES: usize = 32;
const MAX_CONTROLS: usize = 512;

#[derive(Debug)]
pub struct Scheme {
    pub name: String,
    pub profile: Profile,
    pub skipped: usize,
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn decode(bytes: &[u8]) -> io::Result<Cow<'_, str>> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(invalid(
            "Choose a nonempty control export of at most 1 MiB.",
        ));
    }
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let (pairs, rest) = bytes[2..].as_chunks::<2>();
        if !rest.is_empty() {
            return Err(invalid("Incomplete UTF-16 control export."));
        }
        let little = bytes[0] == 0xff;
        let units = pairs.iter().map(|&pair| {
            if little {
                u16::from_le_bytes(pair)
            } else {
                u16::from_be_bytes(pair)
            }
        });
        return char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .map(Cow::Owned)
            .map_err(|_| invalid("Invalid UTF-16 control export."));
    }
    std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
        .map(Cow::Borrowed)
        .map_err(|_| invalid("Choose a readable BlueStacks JSON export."))
}

fn field<'a>(object: &'a Value, name: &str) -> Option<&'a Value> {
    object
        .as_object()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

fn list(value: &Value) -> Option<&[Value]> {
    field(value, "$values")
        .unwrap_or(value)
        .as_array()
        .map(Vec::as_slice)
}

fn name(scheme: &Value, index: usize) -> String {
    let label: String = field(scheme, "Name")
        .and_then(Value::as_str).unwrap_or_default().trim().chars()
        .filter(|c| !c.is_control() && !matches!(c, '&' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'))
        .take(48).collect();
    if label.trim().is_empty() {
        format!("Scheme {}", index + 1)
    } else {
        label
    }
}

fn percent(value: &Value) -> Option<u16> {
    let n = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) if s.len() <= 32 => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (0.0..=100.0)
        .contains(&n)
        .then(|| (n * 65535.0 / 100.0).round() as u16)
}

fn label(value: &Value) -> Option<&str> {
    let s = value.as_str()?;
    (s.len() <= 12 && s.bytes().all(|b| (32..=126).contains(&b))).then_some(s.trim())
}

fn binding(control: &Value) -> Option<(bool, Binding)> {
    if ["Enabled", "IsEnabled"]
        .iter()
        .any(|k| field(control, k).is_some_and(|v| v.as_bool() != Some(true)))
    {
        return None;
    }
    let raw = field(control, "$type")
        .or_else(|| field(control, "Type"))?
        .as_str()?;
    let kind = raw.split(',').next()?.trim().rsplit(['.', '+']).next()?;
    let stick = kind.eq_ignore_ascii_case("Dpad");
    if !stick && !kind.eq_ignore_ascii_case("Tap") && !kind.eq_ignore_ascii_case("TapSpot") {
        return None;
    }
    let key = if let Some(value) = field(control, "Key").or_else(|| field(control, "KeyName")) {
        label(value)?.to_owned()
    } else if stick {
        // Direction letters describe the original PC mapping without assuming WASD.
        let mut letters = String::new();
        for direction in ["Up", "Left", "Down", "Right"] {
            let key = field(control, &format!("Key{direction}"))
                .or_else(|| field(control, &format!("Key_{direction}")))
                .and_then(label);
            if let Some(letter) = key.filter(|s| s.len() == 1) {
                letters.push_str(letter);
            }
        }
        if letters.len() == 4 {
            letters
        } else {
            String::new()
        }
    } else {
        return None;
    };
    if !stick && key.is_empty() {
        return None;
    }
    Some((
        stick,
        Binding {
            x: percent(field(control, "X")?)?,
            y: percent(field(control, "Y")?)?,
            key,
        },
    ))
}

pub fn parse(bytes: &[u8], package: &str) -> io::Result<Vec<Scheme>> {
    if !valid_package(package) {
        return Err(invalid("Select an Android package first."));
    }
    let root: Value = serde_json::from_str(&decode(bytes)?)
        .map_err(|_| invalid("The file must be a BlueStacks JSON control export."))?;
    let schemes = if let Some(values) = field(&root, "ControlSchemes") {
        list(values).ok_or_else(|| invalid("Expected a list of control schemes."))?
    } else if root.is_array() {
        list(&root).ok_or_else(|| invalid("Expected control schemes."))?
    } else {
        std::slice::from_ref(&root)
    };
    if schemes.len() > MAX_SCHEMES {
        return Err(invalid("Import at most 32 control schemes at a time."));
    }
    let mut result = Vec::new();
    for (i, scheme) in schemes.iter().enumerate() {
        let controls = field(scheme, "GameControls")
            .or_else(|| field(scheme, "Controls"))
            .and_then(list)
            .ok_or_else(|| invalid("A scheme is missing its GameControls list."))?;
        if controls.len() > MAX_CONTROLS {
            return Err(invalid("A scheme exceeds the limit of 512 controls."));
        }
        let mut profile = Profile::new(package);
        let mut skipped = controls.len();
        let mut next = 1;
        for control in controls {
            let Some((stick, target)) = binding(control) else {
                continue;
            };
            let index = if stick { 0 } else { next };
            if index >= profile.bindings.len() || profile.bindings[index].is_some() {
                continue;
            }
            profile.bindings[index] = Some(target);
            if !stick {
                next += 1;
            }
            skipped -= 1;
        }
        if skipped != controls.len() {
            profile
                .encode()
                .map_err(|_| invalid("Invalid Android package or control values."))?;
            result.push(Scheme {
                name: name(scheme, i),
                profile,
                skipped,
            });
        }
    }
    if result.is_empty() {
        return Err(invalid(
            "No supported tap or Dpad targets were found. Create a layout manually.",
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: &str = "com.dts.freefireth";
    const EXAMPLE: &str = r#"{"ControlSchemes":[
      {"Name":"Standard","GameControls":[
        {"$type":"BlueStacks.Common.Tap, BlueStacks.Common","X":100,"Y":0,"Key":"Space"},
        {"$type":"Dpad, BlueStacks","X":20.0,"Y":"75.0","KeyUp":"W","KeyLeft":"A","KeyDown":"S","KeyRight":"D"},
        {"$type":"Script, BlueStacks","X":22,"Y":33,"Key":"Q","Commands":["tap 22 33"]},
        {"$type":"Tap","X":22,"Y":33,"Key":"R","Enabled":false}
      ]},
      {"Name":"Compact","gameControls":{"$values":[
        {"type":"tap","x":"50","y":12.5,"KeyName":"F"},
        {"$type":"TapSpot, BlueStacks","X":"25","Y":50,"Key":"R","Key_alt":"T"}
      ]}}
    ]}"#;

    #[test]
    fn independent_schemes_and_axis_normalization() -> io::Result<()> {
        let schemes = parse(EXAMPLE.as_bytes(), GAME)?;
        assert_eq!(schemes.len(), 2);
        let first = &schemes[0];
        assert_eq!(first.profile.package, GAME);
        assert_eq!(first.name, "Standard");
        assert_eq!(first.skipped, 2);
        let stick = first.profile.bindings[0]
            .as_ref()
            .ok_or_else(|| invalid("missing stick"))?;
        assert_eq!(
            (stick.x, stick.y, stick.key.as_str()),
            (13107, 49151, "WASD")
        );
        let tap = first.profile.bindings[1]
            .as_ref()
            .ok_or_else(|| invalid("missing tap"))?;
        assert_eq!((tap.x, tap.y, tap.key.as_str()), (65535, 0, "Space"));
        assert!(schemes[1].profile.bindings[0].is_none());
        let tap = schemes[1].profile.bindings[1]
            .as_ref()
            .ok_or_else(|| invalid("missing tap"))?;
        assert_eq!((tap.x, tap.y, tap.key.as_str()), (32768, 8192, "F"));
        let spot = schemes[1].profile.bindings[2]
            .as_ref()
            .ok_or_else(|| invalid("missing TapSpot"))?;
        assert_eq!((spot.x, spot.y, spot.key.as_str()), (16384, 32768, "R"));
        Ok(())
    }

    #[test]
    fn rejects_invalid_documents_and_unsafe_controls() {
        for bytes in [
            b"".as_slice(),
            b"\xff\xfe\x01",
            b"\xfe\xff\xd8\x00",
            b"\xff\x00",
            b"{}",
            br#"{"ControlSchemes":{}}"#,
            br#"{"GameControls":[
                {"Type":"Tap","X":"NaN","Y":1,"Key":"F"},
                {"Type":"Tap","X":-1,"Y":2,"Key":"F"},
                {"Type":"Tap","X":1,"Y":101,"Key":"F"},
                {"Type":"Tap","X":1,"Y":2,"Key":"very long key name"},
                {"Type":"Tap","X":1,"Y":2,"Key":"F\u0000"},
                {"Type":"Tap","X":1,"Y":2,"Key":"F\u202e"},
                {"Type":"TapRepeat","X":1,"Y":2,"Key":"F"},
                {"$type":"Script","Type":"Tap","X":1,"Y":2,"Key":"F"}
            ]}"#,
        ] {
            assert!(parse(bytes, GAME).is_err());
        }
        assert!(parse(&vec![0; MAX_BYTES + 1], GAME).is_err());
        assert!(parse(EXAMPLE.as_bytes(), "../bad").is_err());
    }

    #[test]
    fn export_encodings_limits_and_capacity() -> io::Result<()> {
        let text = |n: usize| {
            format!(
                r#"{{"GameControls":[{}]}}"#,
                vec![r#"{"Type":"Tap","X":50,"Y":50,"Key":"F"}"#; n].join(",")
            )
        };
        let encoded: Vec<u8> = std::iter::once(0xfeffu16)
            .chain(text(10).encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        let schemes = parse(&encoded, GAME)?;
        assert_eq!(schemes[0].name, "Scheme 1");
        assert_eq!(schemes[0].skipped, 2);
        assert!(schemes[0].profile.bindings[0].is_none());
        assert!(parse(text(MAX_CONTROLS + 1).as_bytes(), GAME).is_err());
        let list = format!("[{}]", vec![text(1); MAX_SCHEMES + 1].join(","));
        assert!(parse(list.as_bytes(), GAME).is_err());
        Ok(())
    }
}
