use serde::Serialize;

use crate::active_monitor::MonitorWorkArea;
use crate::dictation::problem::Problem;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum AskCardView {
    Hidden,
    Thinking {
        question: String,
    },
    Streaming {
        question: String,
        answer: String,
    },
    Done {
        question: String,
        answer: String,
        truncated: bool,
    },
    #[serde(rename_all = "camelCase")]
    Error {
        question: String,
        problem: Problem,
        can_open_settings: bool,
    },
}

impl AskCardView {
    pub(crate) fn is_generating(&self) -> bool {
        matches!(self, Self::Thinking { .. } | Self::Streaming { .. })
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum CardPlacement {
    /// Anchor bottom-center inside the captured screen work area when coordinates are available.
    Anchored {
        anchor: Option<MonitorWorkArea>,
        bottom_offset: f64,
    },
    /// Keep the user-dragged top-left corner fixed when space allows, clamping against the screen
    /// bottom edge so streaming growth stays visible.
    UserPositioned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResizeAction {
    None,
    RefreshShadow { session_id: u64 },
    ApplyGeometry { session_id: u64 },
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SessionGeometry {
    pub(super) height: f64,
    pub(super) user_positioned: bool,
    pub(super) anchor: Option<MonitorWorkArea>,
}

pub(super) struct CardState {
    pub(super) view: AskCardView,
    pub(super) height: f64,
    /// Monotonic identifier bumped whenever a card session ends or starts fresh, allowing queued
    /// main-thread geometry/drag closures from an earlier session to be discarded safely.
    pub(super) session_id: u64,
    /// Work area locked when the card opens for one ask session, so streaming growth stays
    /// anchored to the same screen even if the user moves the pointer elsewhere.
    pub(super) anchor: Option<MonitorWorkArea>,
    /// Set once the user drags the card during the current display session so streaming resizes
    /// and completion updates keep the dragged position instead of snapping back to bottom-center.
    pub(super) user_positioned: bool,
    /// Prompts one native shadow refresh after the webview reports its rendered height for a show,
    /// because transparent panels can otherwise cache an empty shadow before first paint.
    pub(super) shadow_dirty: bool,
}

impl CardState {
    pub(super) fn new() -> Self {
        Self {
            view: AskCardView::Hidden,
            height: 0.0,
            session_id: 0,
            anchor: None,
            user_positioned: false,
            shadow_dirty: false,
        }
    }

    pub(super) fn active_session_id(&self) -> Option<u64> {
        (self.view != AskCardView::Hidden).then_some(self.session_id)
    }

    pub(super) fn is_hidden_session(&self, session_id: u64) -> bool {
        self.view == AskCardView::Hidden && self.session_id == session_id
    }

    pub(super) fn geometry_for_session(&self, session_id: u64) -> Option<SessionGeometry> {
        if self.view == AskCardView::Hidden || self.session_id != session_id {
            return None;
        }
        Some(SessionGeometry {
            height: self.height,
            user_positioned: self.user_positioned,
            anchor: self.anchor,
        })
    }

    pub(super) fn apply_thinking(&mut self, question: String) -> AskCardView {
        self.view = AskCardView::Thinking { question };
        self.view.clone()
    }

    pub(super) fn apply_delta(&mut self, delta: &str) -> Option<AskCardView> {
        if delta.is_empty() {
            return None;
        }
        match &mut self.view {
            AskCardView::Thinking { question } => {
                let next = AskCardView::Streaming {
                    question: question.clone(),
                    answer: delta.to_owned(),
                };
                self.view = next.clone();
                Some(next)
            }
            AskCardView::Streaming { answer, .. } => {
                answer.push_str(delta);
                Some(self.view.clone())
            }
            _ => None,
        }
    }

    pub(super) fn apply_done(
        &mut self,
        question: String,
        answer: String,
        truncated: bool,
    ) -> AskCardView {
        self.view = AskCardView::Done {
            question,
            answer,
            truncated,
        };
        self.view.clone()
    }

    pub(super) fn apply_error(
        &mut self,
        question: String,
        problem: Problem,
        can_open_settings: bool,
    ) -> AskCardView {
        self.view = AskCardView::Error {
            question,
            problem,
            can_open_settings,
        };
        self.view.clone()
    }

    pub(super) fn apply_hidden(&mut self) -> (AskCardView, bool, u64) {
        let was_generating = self.view.is_generating();
        self.view = AskCardView::Hidden;
        self.session_id = self.session_id.wrapping_add(1);
        self.anchor = None;
        self.user_positioned = false;
        self.shadow_dirty = false;
        (self.view.clone(), was_generating, self.session_id)
    }

    /// Marks the active session as user-positioned before invoking the native drag loop so any
    /// streaming resize dispatched while dragging does not snap the card back to bottom-center.
    /// Returns the prior `user_positioned` value so failed drag attempts can roll back.
    pub(super) fn begin_drag(&mut self, session_id: u64) -> Option<bool> {
        if self.view == AskCardView::Hidden || self.session_id != session_id {
            return None;
        }
        let previous = self.user_positioned;
        self.user_positioned = true;
        Some(previous)
    }

    pub(super) fn rollback_drag(&mut self, session_id: u64, previous_user_positioned: bool) {
        if self.session_id == session_id {
            self.user_positioned = previous_user_positioned;
        }
    }

    pub(super) fn set_anchor_for_session(
        &mut self,
        session_id: u64,
        anchor: Option<MonitorWorkArea>,
    ) {
        if self.view != AskCardView::Hidden && self.session_id == session_id {
            self.anchor = anchor;
        }
    }

    pub(super) fn prepare_show(
        &mut self,
        config: &crate::AskCardConfig,
        reset_anchor: bool,
    ) -> u64 {
        if reset_anchor || self.height <= 0.0 {
            self.height = config.min_height;
        }
        if reset_anchor {
            self.session_id = self.session_id.wrapping_add(1);
            self.anchor = None;
            self.user_positioned = false;
        }
        self.shadow_dirty = true;
        self.session_id
    }

    pub(super) fn prepare_resize(
        &mut self,
        requested: f64,
        config: &crate::AskCardConfig,
    ) -> ResizeAction {
        if self.view == AskCardView::Hidden {
            return ResizeAction::None;
        }
        let clamped = clamp_height(requested, config);
        if (self.height - clamped).abs() < 1.0 {
            if self.shadow_dirty {
                self.shadow_dirty = false;
                return ResizeAction::RefreshShadow {
                    session_id: self.session_id,
                };
            }
            return ResizeAction::None;
        }
        self.height = clamped;
        self.shadow_dirty = false;
        ResizeAction::ApplyGeometry {
            session_id: self.session_id,
        }
    }
}

pub(super) fn clamp_height(requested: f64, config: &crate::AskCardConfig) -> f64 {
    if !requested.is_finite() {
        return config.min_height;
    }
    requested.clamp(config.min_height, config.max_height)
}
