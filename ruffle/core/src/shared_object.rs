//! Shared object logic common to AVM1 and AVM2.

/// Returns the storage key of the local shared object accessed by
/// `SharedObject.getLocal(name, local_path, secure)` from a movie at `movie_url`,
/// or `None` when the shared object can't be created.
///
/// AQW patch: `caller_url` is the URL of the SWF whose code made the call, which `secure` is
/// checked against; the key still comes from `movie_url`. In a browser both are the game's own
/// HTTPS loader, but BeastQuest's root movie is its local host movie (file://) while the game
/// (Game.swf, charselect.swf) comes over HTTPS and asks for `getLocal("AQWChars", "/", true)`.
/// The secure flag is not part of the key, so that call reads the object the game wrote without
/// it. A secure call from a local SWF still fails, as in Flash Player.
pub fn local_shared_object_key(
    movie_url: &str,
    caller_url: &str,
    name: &str,
    local_path: Option<&str>,
    secure: bool,
) -> Option<String> {
    // TODO: It appears that Flash does some kind of escaping here:
    // the name "foo\uD800" correspond to a file named "fooE#FB#FB#D.sol".

    const INVALID_CHARS: &str = "~%&\\;:\"',<>?# ";
    if name.contains(|c| INVALID_CHARS.contains(c)) {
        tracing::error!("SharedObject::get_local: Invalid character in name {name:?}");
        return None;
    }

    let mut movie_url = if let Ok(url) = url::Url::parse(movie_url) {
        url
    } else {
        tracing::error!("SharedObject::get_local: Unable to parse movie URL");
        return None;
    };
    movie_url.set_query(None);
    movie_url.set_fragment(None);

    // Secure parameter disallows using the shared object from non-HTTPS.
    // AQW patch: checked against the calling SWF (see above).
    let caller_is_https = url::Url::parse(caller_url).is_ok_and(|url| url.scheme() == "https");
    if secure && !caller_is_https {
        tracing::warn!(
            "SharedObject.get_local: Tried to load a secure shared object {name:?} from non-HTTPS origin"
        );
        return None;
    }

    // Shared objects are sandboxed per-domain.
    // By default, they are keyed based on the SWF URL, but the `localHost` parameter can modify this path.
    let mut movie_path = movie_url.path();
    // Remove leading/trailing slashes.
    movie_path = movie_path.strip_prefix('/').unwrap_or(movie_path);
    movie_path = movie_path.strip_suffix('/').unwrap_or(movie_path);

    let movie_host = if movie_url.scheme() == "file" {
        // Remove drive letter on Windows. This is observable, as `localPath` is
        // validated against the path without the drive letter.
        // Flash Player on Linux removes the first path component instead
        // (`/home/user/game.swf` becomes `user/game.swf`), which looks like
        // a bug that came from the drive letter logic. We don't replicate it.
        if let [_, b':', b'/', ..] = movie_path.as_bytes() {
            movie_path = &movie_path[3..];
        }
        "localhost"
    } else {
        match movie_url.host_str().unwrap_or_default() {
            // Local movies use `localhost`, so network movies from `localhost`
            // are stored separately, under `#localhost`, as in Flash Player.
            "localhost" => "#localhost",
            host => host,
        }
    };

    let local_path = if let Some(local_path) = local_path {
        // Empty local path always fails.
        if local_path.is_empty() {
            return None;
        }

        // Remove leading/trailing slashes.
        let local_path = local_path.strip_suffix('/').unwrap_or(local_path);
        let local_path = local_path.strip_prefix('/').unwrap_or(local_path);

        // Verify that local_path is a prefix of the SWF path.
        if movie_path.starts_with(local_path)
            && (local_path.is_empty()
                || movie_path.len() == local_path.len()
                || movie_path[local_path.len()..].starts_with('/'))
        {
            local_path
        } else {
            tracing::warn!("SharedObject.get_local: localPath parameter does not match SWF path");
            return None;
        }
    } else {
        movie_path
    };

    // Final SO path: foo.com/folder/game.swf/SOName
    // SOName may be a path containing slashes. In this case, prefix with # to mimic Flash Player behavior.
    let prefix = if name.contains('/') { "#" } else { "" };
    let full_name = format!("{movie_host}/{local_path}/{prefix}{name}");

    // Avoid any paths with `..` to prevent SWFs from crawling the file system on desktop.
    // Flash will generally fail to save shared objects with a path component starting with `.`,
    // so let's disallow them in the name the SWF chose.
    // AQW patch: the movie's own path may have such a folder, as Linux keeps app data under
    // `~/.local/share`; refusing it there failed every `getLocal` without a local path. Only the
    // `.` and `..` segments themselves are refused in that part, so the key still can't leave
    // the shared objects folder.
    let bad_name = name.split('/').any(|s| s.starts_with('.'));
    let bad_path = full_name.split('/').any(|s| s == "." || s == "..");
    if bad_name || bad_path {
        tracing::error!("SharedObject.get_local: Invalid path with .. segments for {name:?}");
        return None;
    }

    Some(full_name)
}

#[cfg(test)]
mod tests {
    use super::local_shared_object_key;

    /// BeastQuest's host movie (the root movie) on Linux, with app data under `~/.local/share`.
    const LINUX_HOST: &str = "file:///home/p/.local/share/BeastQuest/grimlite.swf";
    /// BeastQuest's host movie on macOS.
    const MAC_HOST: &str =
        "file:///Users/u/Library/Application%20Support/BeastQuest/grimlite.swf";
    /// The game's SWFs, loaded over HTTPS under the host movie.
    const GAME: &str = "https://game.aq.com/game/gamefiles/Game4000r10.swf?ver=1";
    const CHARSELECT: &str =
        "https://game.aq.com/game/gamefiles/interface/CharSelect/charselect.swf?v=5.33";

    fn key(root: &str, caller: &str, name: &str, local_path: Option<&str>, secure: bool) -> Option<String> {
        local_shared_object_key(root, caller, name, local_path, secure)
    }

    #[test]
    fn charselect_reads_the_chars_game_get_char_store_wrote() {
        // Game.getCharStore asks secure first and falls back to the plain call; charselect's
        // manager asks secure with no fallback. All of them must land on one key.
        for root in [LINUX_HOST, MAC_HOST] {
            let written = key(root, GAME, "AQWChars", Some("/"), false);
            assert_eq!(written.as_deref(), Some("localhost//AQWChars"));
            assert_eq!(key(root, GAME, "AQWChars", Some("/"), true), written);
            assert_eq!(key(root, CHARSELECT, "AQWChars", Some("/"), true), written);
        }
    }

    #[test]
    fn secure_needs_an_https_caller() {
        // A local caller (the upstream shared_object_get_local_error test) still fails.
        assert_eq!(key(LINUX_HOST, LINUX_HOST, "so", None, true), None);
        assert_eq!(key(MAC_HOST, MAC_HOST, "AQWChars", Some("/"), true), None);
        assert_eq!(key(LINUX_HOST, "http://game.aq.com/game/Game.swf", "AQWChars", Some("/"), true), None);
        assert_eq!(key(LINUX_HOST, "not a url", "AQWChars", Some("/"), true), None);
        // An HTTPS root and caller, as in a browser.
        let https = "https://game.aq.com/game/Game.swf";
        assert_eq!(
            key(https, https, "AQWChars", Some("/"), true).as_deref(),
            Some("game.aq.com//AQWChars")
        );
    }

    #[test]
    fn a_dot_folder_in_the_movie_path_is_allowed() {
        // AQW_GUID, FBT and FBTSA pass no local path, so the key holds the host movie's path;
        // on Linux that path has `.local` and used to be refused.
        for name in ["AQW_GUID", "FBT", "FBTSA"] {
            assert_eq!(
                key(LINUX_HOST, GAME, name, None, false),
                Some(format!("localhost/home/p/.local/share/BeastQuest/grimlite.swf/{name}"))
            );
        }
        assert_eq!(
            key(LINUX_HOST, GAME, "so", Some("/home/p/.local"), false).as_deref(),
            Some("localhost/home/p/.local/so")
        );
    }

    #[test]
    fn keys_that_loaded_before_are_unchanged() {
        for name in ["AQW_GUID", "FBT", "FBTSA"] {
            assert_eq!(
                key(MAC_HOST, GAME, name, None, false),
                Some(format!(
                    "localhost/Users/u/Library/Application%20Support/BeastQuest/grimlite.swf/{name}"
                ))
            );
        }
        for root in [LINUX_HOST, MAC_HOST] {
            for name in ["AQWChars", "AQWUserPref", "AQLite_Data", "ignoreList"] {
                assert_eq!(key(root, GAME, name, Some("/"), false), Some(format!("localhost//{name}")));
            }
        }
        assert_eq!(
            key(GAME, GAME, "so", None, false).as_deref(),
            Some("game.aq.com/game/gamefiles/Game4000r10.swf/so")
        );
    }

    #[test]
    fn dot_segments_and_dot_names_are_still_refused() {
        for name in [".hidden", "a/../b", "a/./b", "..", "a/.b"] {
            assert_eq!(key(LINUX_HOST, GAME, name, Some("/"), false), None, "{name}");
        }
        // A local path must be a prefix of the movie path, so it can't add `..` either.
        assert_eq!(key(LINUX_HOST, GAME, "so", Some("/home/p/.."), false), None);
        assert_eq!(key(LINUX_HOST, GAME, "so", Some("/home/q"), false), None);
        // The movie URL's own dot segments are resolved when it is parsed.
        assert_eq!(
            key("file:///home/p/x/../.local/m.swf", GAME, "so", None, false).as_deref(),
            Some("localhost/home/p/.local/m.swf/so")
        );
    }
}
