#[cfg(target_os = "linux")]
use zbus::zvariant::{OwnedValue, Value};

#[cfg(target_os = "linux")]
const PORTAL_DESTINATION: &str = "org.freedesktop.portal.Desktop";
#[cfg(target_os = "linux")]
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
#[cfg(target_os = "linux")]
const SETTINGS_INTERFACE: &str = "org.freedesktop.portal.Settings";
#[cfg(target_os = "linux")]
const CLOCK_NAMESPACE: &str = "org.gnome.desktop.interface";
#[cfg(target_os = "linux")]
const CLOCK_KEY: &str = "clock-format";
#[cfg(target_os = "linux")]
const UNKNOWN_METHOD_ERROR: &str = "org.freedesktop.DBus.Error.UnknownMethod";

#[cfg(target_os = "linux")]
pub(super) fn uses_12_hour_clock() -> Option<bool> {
    let value = read_portal_clock_format()?;
    parse_portal_value(&value)
}

#[cfg(target_os = "linux")]
fn is_unknown_method(error: &zbus::Error) -> bool {
    matches!(
        error,
        zbus::Error::MethodError(name, _, _) if name.as_str() == UNKNOWN_METHOD_ERROR
    )
}

#[cfg(target_os = "linux")]
fn read_portal_clock_format() -> Option<OwnedValue> {
    let connection = zbus::blocking::Connection::session().ok()?;
    let args = (CLOCK_NAMESPACE, CLOCK_KEY);
    let reply = match connection.call_method(
        Some(PORTAL_DESTINATION),
        PORTAL_PATH,
        Some(SETTINGS_INTERFACE),
        "ReadOne",
        &args,
    ) {
        Ok(reply) => reply,
        Err(error) if is_unknown_method(&error) => connection
            .call_method(
                Some(PORTAL_DESTINATION),
                PORTAL_PATH,
                Some(SETTINGS_INTERFACE),
                "Read",
                &args,
            )
            .ok()?,
        Err(_) => return None,
    };
    reply.body().deserialize().ok()
}

#[cfg(target_os = "linux")]
fn parse_portal_value(mut value: &Value<'_>) -> Option<bool> {
    while let Value::Value(inner) = value {
        value = inner;
    }
    match value {
        Value::Str(text) => parse_clock_format(text.as_str()),
        _ => None,
    }
}

fn parse_clock_format(value: &str) -> Option<bool> {
    match value {
        "12h" => Some(true),
        "24h" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_clock_format;

    #[test]
    fn parses_portal_clock_format_strings() {
        assert_eq!(parse_clock_format("12h"), Some(true));
        assert_eq!(parse_clock_format("24h"), Some(false));
        assert_eq!(parse_clock_format(""), None);
        assert_eq!(parse_clock_format("12"), None);
        assert_eq!(parse_clock_format("24"), None);
        assert_eq!(parse_clock_format("12H"), None);
        assert_eq!(parse_clock_format("unknown"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unwraps_single_and_double_portal_variants() {
        use zbus::zvariant::{LE, OwnedValue, Value, serialized::Context, to_bytes};

        use super::parse_portal_value;

        let single = Value::from("12h");
        assert_eq!(parse_portal_value(&single), Some(true));

        let double = Value::Value(Box::new(Value::from("24h")));
        assert_eq!(parse_portal_value(&double), Some(false));

        assert_eq!(parse_portal_value(&Value::U32(1)), None);
        assert_eq!(
            parse_portal_value(&Value::Value(Box::new(Value::Bool(true)))),
            None
        );

        let context = Context::new_dbus(LE, 0);
        let read_one_wire = to_bytes(context, &Value::from("12h")).unwrap();
        let (read_one_value, _): (OwnedValue, _) = read_one_wire.deserialize().unwrap();
        assert_eq!(parse_portal_value(&read_one_value), Some(true));

        let read_v1_wire = to_bytes(context, &Value::Value(Box::new(Value::from("24h")))).unwrap();
        let (read_v1_value, _): (OwnedValue, _) = read_v1_wire.deserialize().unwrap();
        assert_eq!(parse_portal_value(&read_v1_value), Some(false));
    }
}
