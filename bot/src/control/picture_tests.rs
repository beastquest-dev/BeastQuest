//! The one call for a picture of one tab's game (`ControlHost::tab_picture`): it names the tab
//! it wants, the app draws that tab and no other, and every failure says why in one line.

use super::exec::{AppExecutor, ControlHost};
use super::protocol::{ControlError, ErrorCode};
use super::registry::TabRegistry;
use crate::Bot;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;

/// An app that records which tab it was asked to draw and answers with a canned result.
struct DrawsTabs {
    asked: Mutex<Vec<u64>>,
    answer: fn(u64) -> Result<Vec<u8>, ControlError>,
}

impl AppExecutor for DrawsTabs {
    fn select_tab(&self, _tab: u64, _timeout: Duration) -> Result<(), ControlError> {
        panic!("a tab picture must not switch the shown tab");
    }

    fn screenshot(&self, _timeout: Duration) -> Result<Vec<u8>, ControlError> {
        panic!("a tab picture must not take a picture of the whole window");
    }

    fn tab_picture(&self, tab: u64, _timeout: Duration) -> Result<Vec<u8>, ControlError> {
        self.asked.lock().push(tab);
        (self.answer)(tab)
    }
}

/// An app that only has the two required calls (tests, headless).
struct NoTabPictures;

impl AppExecutor for NoTabPictures {
    fn select_tab(&self, _tab: u64, _timeout: Duration) -> Result<(), ControlError> {
        Ok(())
    }

    fn screenshot(&self, _timeout: Duration) -> Result<Vec<u8>, ControlError> {
        Ok(vec![1])
    }
}

fn host_with_tabs(ids: &[u64]) -> (Arc<ControlHost>, Vec<Arc<Bot>>) {
    let registry = Arc::new(TabRegistry::default());
    let bots: Vec<Arc<Bot>> = ids
        .iter()
        .map(|id| {
            let bot = Bot::new();
            registry.register(*id, &bot);
            bot
        })
        .collect();
    let dir = std::env::temp_dir().join(format!("bqc-picture-{}", std::process::id()));
    let host = Arc::new(ControlHost::new(
        registry,
        dir.join("library"),
        dir.join("scripts-state.json"),
    ));
    (host, bots)
}

fn tab_png(tab: u64) -> Result<Vec<u8>, ControlError> {
    Ok(vec![0x89, b'P', b'N', b'G', tab as u8])
}

fn one_line_refusal(e: &ControlError) {
    assert!(e.message.starts_with("no screenshot: "), "{}", e.message);
    assert!(!e.message.contains('\n'), "{}", e.message);
}

/// The background tab is drawn, not the shown one: the app is asked for exactly the tab named.
#[test]
fn a_tab_picture_draws_the_named_tab_even_when_another_is_shown() {
    let (host, _bots) = host_with_tabs(&[1, 2]);
    host.registry.set_active(1);
    let app = Arc::new(DrawsTabs {
        asked: Mutex::new(Vec::new()),
        answer: tab_png,
    });
    host.set_app(Some(app.clone()));
    let png = host
        .tab_picture(2, Duration::from_secs(1))
        .expect("a picture");
    assert_eq!(png.last(), Some(&2), "the picture is of tab 2");
    assert_eq!(*app.asked.lock(), vec![2]);
    assert_eq!(
        host.registry.active_id(),
        Some(1),
        "the shown tab did not change"
    );
}

#[test]
fn a_tab_that_is_not_open_is_never_drawn() {
    let (host, _bots) = host_with_tabs(&[1]);
    let app = Arc::new(DrawsTabs {
        asked: Mutex::new(Vec::new()),
        answer: tab_png,
    });
    host.set_app(Some(app.clone()));
    let e = host
        .tab_picture(7, Duration::from_secs(1))
        .expect_err("no tab 7");
    assert_eq!(e.code, ErrorCode::NoTab);
    one_line_refusal(&e);
    assert!(app.asked.lock().is_empty());
}

/// Every way it can fail says why in one line, and an empty image is a failure, never a picture.
#[test]
fn a_tab_picture_that_cannot_be_made_says_why_in_one_line() {
    let (host, _bots) = host_with_tabs(&[1]);
    let e = host
        .tab_picture(1, Duration::from_secs(1))
        .expect_err("no window yet");
    assert_eq!(e.code, ErrorCode::AppUnavailable);
    one_line_refusal(&e);

    host.set_app(Some(Arc::new(NoTabPictures)));
    let e = host
        .tab_picture(1, Duration::from_secs(1))
        .expect_err("a host without tab pictures");
    assert_eq!(e.code, ErrorCode::AppUnavailable);
    one_line_refusal(&e);

    host.set_app(Some(Arc::new(DrawsTabs {
        asked: Mutex::new(Vec::new()),
        answer: |_| Ok(Vec::new()),
    })));
    let e = host
        .tab_picture(1, Duration::from_secs(1))
        .expect_err("an empty image");
    one_line_refusal(&e);

    host.set_app(Some(Arc::new(DrawsTabs {
        asked: Mutex::new(Vec::new()),
        answer: |_| {
            Err(ControlError::new(
                ErrorCode::Refused,
                "no screenshot: the tab shows the game's login or server screen; log in and join a map first",
            ))
        },
    })));
    let e = host
        .tab_picture(1, Duration::from_secs(1))
        .expect_err("at the login screen");
    assert_eq!(e.code, ErrorCode::Refused);
    one_line_refusal(&e);
}
