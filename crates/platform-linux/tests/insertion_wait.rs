use std::time::{Duration, Instant};

use platform_linux::{InsertionTuning, OfferNews, PlatformConfig, WaitStep, wait_step};

fn tuning(quiet_ms: u64, unread_ms: u64, failed_ms: u64) -> InsertionTuning {
    let mut cfg = PlatformConfig::bundled().unwrap().insertion;
    cfg.restore_quiet_after_read_ms = quiet_ms;
    cfg.restore_unread_timeout_ms = unread_ms;
    cfg.restore_after_failed_paste_ms = failed_ms;
    cfg
}

#[test]
fn unread_paste_waits_for_the_unread_timeout_and_failed_paste_for_the_short_wait() {
    let t = tuning(200, 8000, 500);
    let start = Instant::now();
    let news = OfferNews::default();

    assert_eq!(
        wait_step(&t, &news, start, start, true),
        WaitStep::Wait(Duration::from_millis(8000))
    );
    assert_eq!(
        wait_step(&t, &news, start, start + Duration::from_millis(8000), true),
        WaitStep::Done
    );
    assert_eq!(
        wait_step(&t, &news, start, start, false),
        WaitStep::Wait(Duration::from_millis(500))
    );
    assert_eq!(
        wait_step(&t, &news, start, start + Duration::from_millis(500), false),
        WaitStep::Done
    );
}

#[test]
fn read_paste_waits_for_quiet_period_capped_at_unread_timeout() {
    let t = tuning(200, 1000, 500);
    let start = Instant::now();
    let read_at = start + Duration::from_millis(50);
    let news = OfferNews {
        last_read: Some(read_at),
        ..OfferNews::default()
    };
    assert_eq!(
        wait_step(&t, &news, start, read_at, true),
        WaitStep::Wait(Duration::from_millis(200))
    );
    assert_eq!(
        wait_step(&t, &news, start, read_at + Duration::from_millis(200), true),
        WaitStep::Done
    );

    let late_read = start + Duration::from_millis(950);
    let late_news = OfferNews {
        last_read: Some(late_read),
        ..OfferNews::default()
    };
    assert_eq!(
        wait_step(&t, &late_news, start, late_read, true),
        WaitStep::Wait(Duration::from_millis(50))
    );
}

#[test]
fn replaced_ends_immediately_and_superseded_ends_once_read() {
    let t = tuning(200, 8000, 500);
    let start = Instant::now();

    let replaced = OfferNews {
        replaced: true,
        ..OfferNews::default()
    };
    assert_eq!(wait_step(&t, &replaced, start, start, true), WaitStep::Done);

    let superseded_unread = OfferNews {
        superseded: true,
        ..OfferNews::default()
    };
    assert_eq!(
        wait_step(&t, &superseded_unread, start, start, true),
        WaitStep::Wait(Duration::from_millis(8000))
    );

    let superseded_read = OfferNews {
        superseded: true,
        last_read: Some(start),
        ..OfferNews::default()
    };
    assert_eq!(
        wait_step(&t, &superseded_read, start, start, true),
        WaitStep::Done
    );
}
