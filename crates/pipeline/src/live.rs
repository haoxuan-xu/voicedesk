use dictation_api::TextInjector;
use dictation_types::{AppError, InsertOutcome};

/// Tracks live cursor text replacement: committed text before the pending tail is never passed
/// back to [`TextInjector::replace_pending`] and therefore cannot be deleted.
pub(crate) struct LiveOutput {
    active: bool,
    preceding_char: Option<char>,
    committed: bool,
    pending: String,
    pending_has_leading_space: bool,
}

pub(crate) enum LiveStep {
    Inactive,
    Unchanged,
    Updated(InsertOutcome),
    /// Carries any tentative text that remained on screen before live replacement failed.
    FellBack(String),
}

impl LiveOutput {
    pub(crate) fn new(active: bool, preceding_char: Option<char>) -> Self {
        Self {
            active,
            preceding_char,
            committed: false,
            pending: String::new(),
            pending_has_leading_space: false,
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Replaces the currently typed pending text with `stable_delta + new_pending`, prepending a
    /// cross-utterance space before the first output when warranted, then keeps only the tentative
    /// tail as the next replaceable pending range.
    pub(crate) fn update(
        &mut self,
        injector: &dyn TextInjector,
        stable_delta: &str,
        new_pending: &str,
    ) -> LiveStep {
        if !self.active {
            return LiveStep::Inactive;
        }
        let first_text = if !stable_delta.is_empty() {
            stable_delta
        } else {
            new_pending
        };
        let add_leading_space = !self.committed
            && !first_text.is_empty()
            && self
                .preceding_char
                .is_some_and(|prev| text::needs_leading_space(prev, first_text));
        let mut next = String::with_capacity(
            usize::from(add_leading_space) + stable_delta.len() + new_pending.len(),
        );
        if add_leading_space {
            next.push(' ');
        }
        next.push_str(stable_delta);
        next.push_str(new_pending);

        let pending_carried_space = add_leading_space && stable_delta.is_empty();
        let next_pending_len = new_pending.len() + usize::from(pending_carried_space);
        let next_pending = &next[next.len() - next_pending_len..];

        if self.pending == next {
            self.pending.clear();
            self.pending.push_str(next_pending);
            self.pending_has_leading_space = pending_carried_space;
            if !stable_delta.is_empty() {
                self.committed = true;
            }
            return LiveStep::Unchanged;
        }
        match injector.replace_pending(&self.pending, &next) {
            Ok(outcome) => {
                self.pending.clear();
                self.pending.push_str(next_pending);
                self.pending_has_leading_space = pending_carried_space;
                if !stable_delta.is_empty() {
                    self.committed = true;
                }
                LiveStep::Updated(outcome)
            }
            Err(error) => {
                let residual = self.fall_back(&error);
                LiveStep::FellBack(residual)
            }
        }
    }

    /// Deletes tentative text still on screen when the dictation is cancelled, leaving
    /// committed text untouched.
    pub(crate) fn clear_pending(&mut self, injector: &dyn TextInjector) {
        self.pending_has_leading_space = false;
        if !self.active || self.pending.is_empty() {
            self.pending.clear();
            return;
        }
        let previous = std::mem::take(&mut self.pending);
        if let Err(error) = injector.replace_pending(&previous, "") {
            log::warn!(
                target: "pipeline",
                "Could not clear pending live text on cancel (kind={}): {error}",
                error.kind.code()
            );
            self.active = false;
        }
    }

    fn fall_back(&mut self, error: &AppError) -> String {
        log::warn!(
            target: "pipeline",
            "Live text replacement failed (kind={}), falling back to while-speaking insertion: {error}",
            error.kind.code()
        );
        self.active = false;
        let residual = std::mem::take(&mut self.pending);
        let had_leading_space = std::mem::take(&mut self.pending_has_leading_space);
        if had_leading_space {
            residual.strip_prefix(' ').unwrap_or(&residual).to_owned()
        } else {
            residual
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use dictation_types::{AppResult, InsertMethod, PermissionKind};

    use super::*;

    struct FakeInjector {
        calls: Mutex<Vec<(String, String)>>,
        fail_next: Mutex<Option<AppError>>,
    }

    impl FakeInjector {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                fail_next: Mutex::new(None),
            }
        }
    }

    impl TextInjector for FakeInjector {
        fn insert(&self, _text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
            Ok(InsertOutcome::success(method))
        }

        fn replace_pending(&self, previous: &str, next: &str) -> AppResult<InsertOutcome> {
            self.calls
                .lock()
                .unwrap()
                .push((previous.to_owned(), next.to_owned()));
            if let Some(error) = self.fail_next.lock().unwrap().take() {
                return Err(error);
            }
            Ok(InsertOutcome::success(InsertMethod::SimulatedTyping))
        }
    }

    #[test]
    fn simultaneous_stable_advance_and_new_pending_locks_committed_prefix() {
        let injector = FakeInjector::new();
        let mut live = LiveOutput::new(true, None);

        assert!(matches!(
            live.update(&injector, "", " wrld"),
            LiveStep::Updated(_)
        ));
        assert!(matches!(
            live.update(&injector, " world", " today"),
            LiveStep::Updated(_)
        ));
        assert!(matches!(
            live.update(&injector, "", " tonight"),
            LiveStep::Updated(_)
        ));
        assert!(matches!(
            live.update(&injector, " tonight", ""),
            LiveStep::Unchanged
        ));
        assert!(!live.has_pending());

        assert_eq!(
            *injector.calls.lock().unwrap(),
            vec![
                (String::new(), " wrld".to_owned()),
                (" wrld".to_owned(), " world today".to_owned()),
                (" today".to_owned(), " tonight".to_owned()),
            ]
        );
    }

    #[test]
    fn clear_pending_failure_disables_live_mode_without_panicking() {
        let injector = FakeInjector::new();
        let mut live = LiveOutput::new(true, None);
        assert!(matches!(
            live.update(&injector, "", "draft"),
            LiveStep::Updated(_)
        ));
        *injector.fail_next.lock().unwrap() = Some(AppError::permission_denied(
            Some(PermissionKind::Accessibility),
            "no accessibility",
        ));

        live.clear_pending(&injector);
        assert!(!live.is_active());
        assert!(!live.has_pending());
        assert!(matches!(
            live.update(&injector, "after", ""),
            LiveStep::Inactive
        ));
    }

    #[test]
    fn update_failure_returns_residual_pending_text_and_deactivates_live_mode() {
        let injector = FakeInjector::new();
        let mut live = LiveOutput::new(true, None);
        assert!(matches!(
            live.update(&injector, "", " draft"),
            LiveStep::Updated(_)
        ));
        *injector.fail_next.lock().unwrap() = Some(AppError::injection("key event lost"));

        assert!(matches!(
            live.update(&injector, "", " revised"),
            LiveStep::FellBack(ref residual) if residual == " draft"
        ));
        assert!(!live.is_active());
        assert!(!live.has_pending());
        assert!(matches!(
            live.update(&injector, "later", ""),
            LiveStep::Inactive
        ));
    }

    #[test]
    fn preceding_char_prepends_space_once_and_strips_it_on_fallback_or_script_switch() {
        let injector = FakeInjector::new();
        let mut live = LiveOutput::new(true, Some('.'));

        assert!(matches!(
            live.update(&injector, "", "draft"),
            LiveStep::Updated(_)
        ));
        assert!(matches!(
            live.update(&injector, "", "你好"),
            LiveStep::Updated(_)
        ));
        assert!(matches!(
            live.update(&injector, "", "world"),
            LiveStep::Updated(_)
        ));
        assert!(matches!(
            live.update(&injector, "world", ""),
            LiveStep::Unchanged
        ));
        assert!(matches!(
            live.update(&injector, "", " next"),
            LiveStep::Updated(_)
        ));
        assert_eq!(
            *injector.calls.lock().unwrap(),
            vec![
                (String::new(), " draft".to_owned()),
                (" draft".to_owned(), "你好".to_owned()),
                ("你好".to_owned(), " world".to_owned()),
                (String::new(), " next".to_owned()),
            ]
        );

        let fallback_injector = FakeInjector::new();
        let mut fallback_live = LiveOutput::new(true, Some('.'));
        assert!(matches!(
            fallback_live.update(&fallback_injector, "", "draft"),
            LiveStep::Updated(_)
        ));
        *fallback_injector.fail_next.lock().unwrap() = Some(AppError::injection("lost"));
        assert!(matches!(
            fallback_live.update(&fallback_injector, "", "revised"),
            LiveStep::FellBack(ref residual) if residual == "draft"
        ));
    }
}
