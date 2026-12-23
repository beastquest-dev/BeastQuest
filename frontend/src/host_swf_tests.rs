//! The host SWF the app ships (`grimlite_bot::HOST_SWF`), run in Ruffle with null backends: no
//! window, no sound, no network (the null navigator reads only `file:` URLs). These call the SWF
//! directly, past the app's own checks, to show the SWF checks again by itself.

use crate::external::GrimliteExternalInterface;
use grimlite_bot::Bot;
use ruffle_core::external::Value;
use ruffle_core::tag_utils::SwfMovieData;
use ruffle_core::{Player, PlayerBuilder};
use std::sync::{Arc, Mutex};

const REFUSED: &str = "[LagKiller] The wallpaper is not a PNG, JPEG or GIF picture, so it was not loaded.";

fn host_player(bot: &Arc<Bot>) -> Arc<Mutex<Player>> {
    let movie = SwfMovieData::from_data(grimlite_bot::HOST_SWF, "file:///host.swf".into(), None, None)
        .expect("the shipped host SWF parses");
    let player = PlayerBuilder::new()
        .with_external_interface(Box::new(GrimliteExternalInterface::new(bot.clone())))
        .with_movie(movie)
        .with_autoplay(true)
        .build();
    player.lock().unwrap().run_frame();
    let ready = bot.logs.debug_lines().iter().any(|l| l.contains("Host SWF ready"));
    assert!(ready, "the host SWF did not start: {:?}", bot.logs.debug_lines());
    player
}

fn b64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn send_wallpaper(player: &Arc<Mutex<Player>>, bytes: &[u8]) {
    player
        .lock()
        .unwrap()
        .call_internal_interface("setLagKillerImage", [Value::String(b64(bytes))]);
}

#[test]
fn the_host_swf_refuses_a_wallpaper_that_is_not_a_picture() {
    let bot = Bot::new();
    let player = host_player(&bot);
    let refusals = || bot.logs.debug_lines().iter().filter(|l| l.contains(REFUSED)).count();
    let mut expected = 0;
    for movie in [
        &b"FWS\x0a\x40\0\0\0 an uncompressed movie"[..],
        b"CWS\x0a\x40\0\0\0 a compressed movie",
        b"ZWS\x0d\x40\0\0\0 a packed movie",
        b"RIFF\x10\0\0\0WEBPVP8L",
        b"just some text",
    ] {
        send_wallpaper(&player, movie);
        expected += 1;
        assert_eq!(refusals(), expected, "{movie:?} was not refused: {:?}", bot.logs.debug_lines());
    }
    for picture in [
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0][..],
        &[0xFF, 0xD8, 0xFF, 0xE0, 0, 0],
        b"GIF89a\x01\0\x01\0",
        b"GIF87a\x01\0\x01\0",
    ] {
        send_wallpaper(&player, picture);
        assert_eq!(refusals(), expected, "{picture:?} was refused");
    }
    // Clearing the wallpaper is not a refusal either.
    player.lock().unwrap().call_internal_interface("setLagKillerImage", [Value::String(String::new())]);
    assert_eq!(refusals(), expected);
}

/// `connectServer` answers what happened, as text the app reads (`server_join_refusal` in the
/// runner). With no game loaded there is no server list, so nothing is joined.
#[test]
fn connect_server_answers_in_words() {
    let bot = Bot::new();
    let player = host_player(&bot);
    let answer = player
        .lock()
        .unwrap()
        .call_internal_interface("connectServer", [Value::String("Twilly".into())]);
    assert_eq!(answer, Value::String("missing".into()));
}
