#[cfg(target_os = "macos")]
use objc2::rc::Retained;
#[cfg(target_os = "macos")]
use objc2::runtime::AnyObject;
#[cfg(target_os = "macos")]
use objc2_foundation::{
    NSArray, NSDateFormatter, NSGlobalDomain, NSLocale, NSString, NSUserDefaults, ns_string,
};

#[cfg(target_os = "macos")]
fn key() -> &'static NSString {
    ns_string!("AppleLanguages")
}

#[cfg(target_os = "macos")]
pub fn languages() -> Vec<String> {
    let defaults = NSUserDefaults::standardUserDefaults();
    let Some(global) = defaults.persistentDomainForName(unsafe { NSGlobalDomain }) else {
        return Vec::new();
    };
    let Some(value) = global.objectForKey(key()) else {
        return Vec::new();
    };
    let Ok(list) = value.downcast::<NSArray>() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item: Retained<AnyObject>| item.downcast::<NSString>().ok())
        .map(|language| language.to_string())
        .collect()
}

fn format_uses_12_hour_clock(format: &str) -> bool {
    format
        .split('\'')
        .step_by(2)
        .any(|part| part.contains(['h', 'K']))
}

#[cfg(target_os = "macos")]
pub(super) fn uses_12_hour_clock() -> Option<bool> {
    Some(
        NSDateFormatter::dateFormatFromTemplate_options_locale(
            ns_string!("j"),
            0,
            Some(&NSLocale::currentLocale()),
        )
        .is_some_and(|format| format_uses_12_hour_clock(&format.to_string())),
    )
}

#[cfg(target_os = "macos")]
pub fn set_preferred(language: Option<&str>) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let Some(language) = language else {
        defaults.removeObjectForKey(key());
        return;
    };
    let tag = crate::i18n::macos_tag(language).unwrap_or(language);
    let list = NSArray::from_retained_slice(&[NSString::from_str(tag)]);
    // SAFETY: an array of strings is a property list object, which is what a default holds.
    unsafe { defaults.setObject_forKey(Some(&list), key()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn reads_the_system_languages() {
        let languages = super::languages();
        println!("system languages: {languages:?}");
        assert!(!languages.is_empty());
    }

    #[test]
    fn parses_hour_template_patterns() {
        assert!(format_uses_12_hour_clock("h a"));
        assert!(format_uses_12_hour_clock("hh a"));
        assert!(format_uses_12_hour_clock("K a"));
        assert!(!format_uses_12_hour_clock("HH"));
        assert!(!format_uses_12_hour_clock("H"));
        assert!(!format_uses_12_hour_clock("k"));
        assert!(!format_uses_12_hour_clock("H 'h'"));
        assert!(!format_uses_12_hour_clock("HH 'K'"));
        assert!(format_uses_12_hour_clock("h 'H' a"));
        assert!(!format_uses_12_hour_clock(""));
    }
}
