# .gbot files: timing

How long a run waits. A gap counts from the last send, so a Bot Delay or a Delay step that already
passed is part of it. Stop ends any wait at once. The numbers live in `bot/src/engine/pace.rs`.

## Keys that change timing

| Key | Effect |
|---|---|
| `BotDelay` | Pause between steps, in ms. A new file starts at 800; a file that sets its own keeps it. |
| `DropDelay` | Extra ms a drop waits before it is asked for, up to 3,000. |
| `Delay` on a packet step | Kept when longer than the packet gap below. |

## What a run waits for

| Step | Wait |
|---|---|
| Raw packet | 2,000 ms before the next step or packet; 700 ms after a skill packet. A repeating packet keeps its own delay, 500 ms at least. |
| Accept or turn in a quest | Up to 3 s for the answer. 2.5 s first when still in a fight. |
| Buy, sell, open a shop | Until the bag changes or the shop opens: up to 3 s, 5 s and 5 s. |
| Bank | One item at a time, up to 3 s each, one retry. |
| Change cell or map | 800 ms between cell jumps and after a failed map change. |
| Map item | 800 ms before, 1.5 s after. |
| Drops | One request at a time, 1 s apart. A drop the game did not give is asked for again when the bag changes. |

With `EnablePickup` on, an item that a "Kill for" or hunt step collects is picked up even when `Drops` leaves it out.

A "Kill for" step with a `QuestId` over 0 kills until that quest can be turned in. Its item is then
not looked at.

A step that did not work says why in the Script log.

Script helpers (`packet.send`) share the raw packet gap. Lua plugins and the Packet Sender window
do not.
