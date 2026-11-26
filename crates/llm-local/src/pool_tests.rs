use std::path::Path;
use std::time::{Duration, Instant};

use dictation_types::ErrorKind;

use crate::pool::HelperPool;
use crate::process::HelperProcess;

fn spawn_long_lived_child() -> HelperProcess {
    #[cfg(unix)]
    {
        HelperProcess::spawn(
            Path::new("/bin/sh"),
            &["-c".to_owned(), "sleep 30".to_owned()],
        )
        .expect("spawn unix sleep child")
    }
    #[cfg(windows)]
    {
        HelperProcess::spawn(
            Path::new("cmd"),
            &["/C".to_owned(), "ping -n 30 127.0.0.1 >nul".to_owned()],
        )
        .expect("spawn windows sleep child")
    }
}

#[test]
fn close_before_activate_stops_already_spawned_child_immediately() {
    let pool = HelperPool::new("test-close-race");
    let worker = spawn_long_lived_child();
    assert!(worker.is_alive_for_reuse());

    pool.close();

    let started = Instant::now();
    let err = pool
        .activate(worker)
        .err()
        .expect("closed pool must reject late activation");
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "stopping late child took {:?}",
        started.elapsed()
    );
}
