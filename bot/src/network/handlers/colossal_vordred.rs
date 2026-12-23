//! Colossal Vordred Auto-Zone packet handler (mirrors Grimlite-Li `HandlerAutoZoneColossalVordred`).

use super::special::{SpecialPacketHandler, SpecialZone, extract_zone_set};
use crate::Bot;
use crate::capture::MessageInfo;
use crate::host::FlashArg;
use crate::log::LogBuffer;
use std::sync::Arc;

#[derive(Default)]
pub struct ColossalVordredHandler;

impl ColossalVordredHandler {
    pub fn zone_coords(zone_set: &str) -> (i32, i32) {
        match zone_set {
            "A" => (731, 461),
            "B" => (700, 321),
            _ => (748, 372),
        }
    }
}

impl SpecialPacketHandler for ColossalVordredHandler {
    fn intercept(
        &self,
        bot: &Arc<Bot>,
        _logs: &LogBuffer,
        _zone: SpecialZone,
        message: &mut MessageInfo,
        outbound: bool,
    ) {
        if outbound {
            return;
        }
        if let Some(zone_set) = extract_zone_set(message) {
            let (x, y) = Self::zone_coords(&zone_set);
            bot.spawn_flash_action("walkTo", vec![FlashArg::from(x), FlashArg::from(y)]);
        }
    }
}
