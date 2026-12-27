use super::protocol::ControlError;
use serde_json::Value;

pub fn look(query: &str) -> Result<Value, ControlError> {
    if query.trim().is_empty() || query.len() > 256 {
        return Err(ControlError::bad_request("Give a wiki name up to 256 bytes long"));
    }
    Ok(crate::lookup::look(query))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::catalogue;

    #[test]
    fn read_only_and_untrusted() {
        let spec = catalogue::find("wiki.look").unwrap();
        assert!(!spec.mutates);
        assert!(spec.reach.helper_allowed());
        assert_eq!(spec.capability.as_str(), "read");
        assert!(look("  ").is_err());
        assert!(look(&"a".repeat(257)).is_err());
        assert_eq!(look("VHL").unwrap()["untrusted_paths"][0], "/matches/*");
    }
}
