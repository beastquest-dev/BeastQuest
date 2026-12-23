package grimlite.host {
    import flash.utils.getTimer;
    import grimoire.game.Player;

    /**
     * Extracts normalized player and combat state snapshots from AQW's `game` object.
     */
    public class StateReader {
        /** Most auras per side, and most players, in one combat state. */
        private static const MAX_AURAS:int = 256;

        private static const PLAYER_STATE_KEYS:Array = [
                "loggedIn", "username",
                "hp", "maxHp", "mp", "maxMp",
                "level", "gold",
                "map", "cell", "pad",
                "state", "alive",
                "targetName", "targetHp", "targetMaxHp",
                "uid", "xp", "coins", "className", "member", "mapLoading",
                "targetMonMapId", "targetMonId", "targetState", "targetCell", "targetIsPlayer",
                "x", "y", "classRank", "server", "serverIp", "loaded", "auraKey"
            ];

        public static function readPlayerState(game:*):Object {
            var out:Object = {
                    loggedIn: false,
                    username: "",
                    hp: 0,
                    maxHp: 0,
                    mp: 0,
                    maxMp: 0,
                    level: 0,
                    gold: 0,
                    map: "",
                    cell: "",
                    pad: "",
                    state: 0,
                    alive: false,
                    targetName: "",
                    targetHp: 0,
                    targetMaxHp: 0,
                    uid: 0,
                    xp: 0,
                    coins: 0,
                    className: "",
                    member: false,
                    mapLoading: false,
                    targetMonMapId: 0,
                    targetMonId: 0,
                    targetState: 0,
                    targetCell: "",
                    targetIsPlayer: false,
                    x: 0,
                    y: 0,
                    classRank: 0,
                    server: "",
                    serverIp: "",
                    loaded: false,
                    selfAuras: [],
                    targetAuras: [],
                    auraKey: ""
                };
            try {
                if (game != null && game.sfc != null && game.sfc.isConnected && game.world != null && game.world.myAvatar != null) {
                    var av:* = game.world.myAvatar;
                    var data:* = av.objData;
                    var leaf:* = av.dataLeaf;
                    out.loggedIn = true;
                    if (data != null) {
                        out.username = String(data.strUsername || "");
                        out.level = int(data.intLevel);
                        out.gold = int(data.intGold);
                        out.xp = int(data.intExp);
                        out.coins = int(data.intCoins);
                        out.className = String(data.strClassName || "");
                        out.member = int(data.iUpgDays) > 0;
                        out.classRank = int(data.iRank);
                    }
                    if (leaf != null) {
                        out.hp = int(leaf.intHP);
                        out.maxHp = int(leaf.intHPMax);
                        out.mp = int(leaf.intMP);
                        out.maxMp = int(leaf.intMPMax);
                        out.state = int(leaf.intState);
                        out.alive = out.hp > 0 && out.state > 0;
                    }
                    else if (data != null) {
                        out.hp = int(data.intHP);
                        out.maxHp = int(data.intHPMax);
                        out.mp = int(data.intMP);
                        out.maxMp = int(data.intMPMax);
                        out.state = int(data.intState);
                        out.alive = out.maxHp == 0 || (out.hp > 0 && out.state > 0);
                    }
                    out.map = String(game.world.strMapName || "");
                    out.cell = String(game.world.strFrame || "");
                    out.pad = String(game.world.strPad || "");
                    out.uid = int(av.uid);
                    out.mapLoading = game.world.mapLoadInProgress == true;
                    if (av.pMC != null) {
                        out.x = int(av.pMC.x);
                        out.y = int(av.pMC.y);
                    }
                    out.loaded = !out.mapLoading && av.items != null && av.items.length > 0 && avatarArtLoaded(av);
                    out.selfAuras = auraList(leaf);
                    if (game.objServerInfo != null) {
                        out.server = String(game.objServerInfo.sName || "");
                        out.serverIp = String(game.objServerInfo.sIP || "");
                    }
                    if (av.target != null) {
                        if (av.target.objData != null) {
                            out.targetName = String(av.target.objData.strMonName || av.target.objData.strUsername || "");
                        }
                        var tLeaf:* = av.target.dataLeaf != null ? av.target.dataLeaf : av.target.objData;
                        if (tLeaf != null) {
                            out.targetHp = int(tLeaf.intHP);
                            out.targetMaxHp = int(tLeaf.intHPMax);
                        }
                        var mLeaf:* = av.target.dataLeaf;
                        if (mLeaf != null && mLeaf.MonMapID != null) {
                            out.targetMonMapId = int(mLeaf.MonMapID);
                            out.targetMonId = int(av.target.objData != null ? av.target.objData.MonID : mLeaf.MonID);
                            out.targetState = int(mLeaf.intState);
                            out.targetCell = String(mLeaf.strFrame || "");
                            out.targetAuras = auraList(mLeaf);
                        }
                        else {
                            out.targetIsPlayer = true;
                        }
                    }
                }
            }
            catch (e:Error) {
            }
            out.auraKey = auraSignature(out.selfAuras) + "|" + auraSignature(out.targetAuras);
            return out;
        }

        /**
         * The live auras on one avatar or monster, one entry per name: `value` sums the entries'
         * values (an entry without one counts 1), `stacks` is the larger of the entry count and the
         * HUD stack count, `dur` is seconds (-1 for no end), `ts` the newest start in Unix ms.
         */
        private static function auraList(leaf:*):Array {
            var list:Array = [];
            if (leaf == null || leaf.auras == null) {
                return list;
            }
            var byName:Object = {};
            for each (var a:* in leaf.auras) {
                if (a == null || !a.nam || a.e == 1) {
                    continue;
                }
                var name:String = String(a.nam);
                var val:Number = Number(a.val);
                if (a.val == null || isNaN(val)) {
                    val = 1;
                }
                var dur:Number = Number(a.dur);
                if (isNaN(dur) || !isFinite(dur) || dur >= 1000000000) {
                    dur = -1;
                }
                var ts:Number = Number(a.ts);
                if (isNaN(ts)) {
                    ts = 0;
                }
                var entry:Object = byName[name];
                if (entry == null) {
                    entry = {name: name, value: 0, stacks: 0, dur: dur, ts: ts};
                    byName[name] = entry;
                    list.push(entry);
                }
                entry.value += val;
                entry.stacks += 1;
                if (ts > entry.ts) {
                    entry.ts = ts;
                    entry.dur = dur;
                }
            }
            var hud:* = leaf.hudAuras;
            if (hud != null) {
                for each (var e:Object in list) {
                    if (hud[e.name] != null) {
                        e.stacks = Math.max(e.stacks, int(hud[e.name].n));
                    }
                }
            }
            list.sortOn("name");
            return list;
        }

        private static function auraSignature(list:Array):String {
            var parts:Array = [];
            for each (var e:Object in list) {
                parts.push(e.name + ":" + e.stacks + ":" + e.value + ":" + e.ts);
            }
            return parts.join(",");
        }

        /**
         * Milliseconds left on the global cooldown, on each skill slot (not counting the global
         * one) and on each action lock (`world.lock`: loadShop, buyItem, equipItem and so on).
         * Reads only: it never clears `OldCD` the way using a skill does.
         */
        public static function readCooldowns(game:*):Object {
            var out:Object = {gcdMs: 0, skills: [], locks: {}};
            try {
                var w:* = game.world;
                var now:Number = new Date().getTime();
                var gcd:Number = Number(w.GCD) - (now - Number(w.GCDTS));
                out.gcdMs = (isNaN(gcd) || gcd < 0) ? 0 : int(gcd);
                var tha:Number = 0;
                if (w.myAvatar != null && w.myAvatar.dataLeaf != null && w.myAvatar.dataLeaf.sta != null) {
                    tha = Number(w.myAvatar.dataLeaf.sta.$tha || 0);
                }
                var hasteMul:Number = 1 - Math.min(Math.max(tha, -1), 0.5);
                var active:Array = w.actions != null ? (w.actions.active as Array) : null;
                if (active != null) {
                    for (var i:int = 0; i < active.length; i++) {
                        var sk:* = active[i];
                        if (sk == null) {
                            out.skills.push(0);
                            continue;
                        }
                        var cd:Number = Math.round(Number(sk.OldCD != null ? sk.OldCD : sk.cd) * hasteMul);
                        var left:Number = cd - (now - Number(sk.ts));
                        out.skills.push((isNaN(left) || left < 0) ? 0 : int(left));
                    }
                }
                if (w.lock != null) {
                    for (var key:String in w.lock) {
                        var lk:* = w.lock[key];
                        if (lk == null) {
                            continue;
                        }
                        var l:Number = Number(lk.cd) - (now - Number(lk.ts));
                        out.locks[key] = (isNaN(l) || l < 0) ? 0 : int(l);
                    }
                }
            }
            catch (e:Error) {
            }
            return out;
        }

        private static function avatarArtLoaded(av:*):Boolean {
            try {
                return av.pMC != null && av.pMC.artLoaded() == true;
            }
            catch (e:Error) {
            }
            return false;
        }

        public static function samePlayerState(a:Object, b:Object):Boolean {
            if (a == null || b == null) {
                return false;
            }
            for each (var key:String in PLAYER_STATE_KEYS) {
                if (a[key] !== b[key]) {
                    return false;
                }
            }
            return true;
        }

        /**
         * The combat state the skill rules read, version 2 (`bot/src/engine/skill_rules/state.rs`).
         * One game read per tick. `ready` keeps today's checks and today's single
         * `Player.SkillAvailable` call per slot, in today's order, and adds the refusals Skua's
         * `canUseSkill` makes; `cdLeftMs` is read before that call and never clears `OldCD`.
         * Read as Skua reads them but unconfirmed against the live game: `skillNames` (`nam`),
         * the stun categories, the potion lockdown, `party` (`uoTree` by `strFrame`), the HUD
         * `end` time behind `secsLeft`, and `targetKey`.
         */
        public static function readCombatState(game:*, withParty:Boolean = false):Object {
            var out:Object = {
                    v: 2,
                    className: "",
                    hp: 0,
                    maxHp: 1,
                    mp: 0,
                    maxMp: 0,
                    hasTarget: false,
                    counterAttack: false,
                    ready: [false, false, false, false, false, false],
                    cdLeftMs: [0, 0, 0, 0, 0, 0],
                    gcdMs: 0,
                    isOk: [false, false, false, false, false, false],
                    skillNames: ["", "", "", "", "", ""],
                    selfAuras: {},
                    targetAuras: {},
                    targetKey: "",
                    party: []
                };
            try {
                if (game != null && game.world != null && game.world.myAvatar != null) {
                    var world:* = game.world;
                    var av:* = world.myAvatar;
                    var data:* = av.objData;
                    var leaf:* = av.dataLeaf;
                    if (data != null && data.strClassName != null) {
                        out.className = String(data.strClassName);
                    }
                    if (leaf != null) {
                        out.hp = int(leaf.intHP);
                        out.maxHp = int(leaf.intHPMax) > 0 ? int(leaf.intHPMax) : 1;
                        out.mp = int(leaf.intMP);
                        out.maxMp = int(leaf.intMPMax);
                        out.selfAuras = ruleAuras(leaf);
                    }
                    else if (data != null) {
                        out.hp = int(data.intHP);
                        out.maxHp = int(data.intHPMax) > 0 ? int(data.intHPMax) : 1;
                        out.mp = int(data.intMP);
                        out.maxMp = int(data.intMPMax);
                    }
                    var hasTgt:Boolean = av.target != null && av.target.dataLeaf != null && int(av.target.dataLeaf.intHP) > 0;
                    out.hasTarget = hasTgt;
                    if (hasTgt) {
                        var tLeaf:* = av.target.dataLeaf;
                        out.targetAuras = ruleAuras(tLeaf);
                        if (tLeaf.auras != null) {
                            for each (var ta:Object in tLeaf.auras) {
                                if (ta != null && ta.nam != null && String(ta.nam).toLowerCase().indexOf("counter attack") > -1) {
                                    out.counterAttack = true;
                                    break;
                                }
                            }
                        }
                        if (tLeaf.MonMapID != null) {
                            var tData:* = av.target.objData;
                            out.targetKey = String(int(tLeaf.MonMapID)) + ":"
                                + String(int(tData != null && tData.MonID != null ? tData.MonID : tLeaf.MonID)) + ":"
                                + String(tLeaf.strFrame || "") + ":"
                                + String(tData != null ? (tData.strMonName || "") : "");
                        }
                    }
                    var cmc:Number = 1.0;
                    if (leaf != null && leaf.sta != null && leaf.sta.$cmc != null) {
                        var parsedCmc:Number = Number(leaf.sta.$cmc);
                        if (!isNaN(parsedCmc)) {
                            cmc = parsedCmc < 0 ? 0 : parsedCmc;
                        }
                    }
                    var now:Number = new Date().getTime();
                    var gcd:Number = Number(world.GCD) - (now - Number(world.GCDTS));
                    out.gcdMs = (isNaN(gcd) || gcd < 0) ? 0 : int(gcd);
                    var tha:Number = 0;
                    if (leaf != null && leaf.sta != null) {
                        tha = Number(leaf.sta.$tha || 0);
                    }
                    var hasteMul:Number = 1 - Math.min(Math.max(isNaN(tha) ? 0 : tha, -1), 0.5);
                    var stunned:Boolean = isStunned(leaf);
                    var potsLocked:Boolean = world.lockdownPots && now - Number(world.lockdownPotsTS) <= 5000;
                    var active:Array = (world.actions != null) ? (world.actions.active as Array) : null;
                    if (active != null) {
                        var i:int;
                        // Cooldowns first: the readiness check below clears OldCD.
                        for (i = 0; i < 6; i++) {
                            var pk:Object = active[i];
                            if (pk == null) {
                                continue;
                            }
                            var cd:Number = Math.round(Number(pk.OldCD != null ? pk.OldCD : pk.cd) * hasteMul);
                            var own:Number = cd - (now - Number(pk.ts));
                            var left:Number = Math.max(0, isNaN(own) ? 0 : own, out.gcdMs);
                            out.cdLeftMs[i] = int(left);
                            out.isOk[i] = pk.isOK == true;
                            out.skillNames[i] = pk.nam != null ? String(pk.nam) : "";
                        }
                        for (i = 0; i < 6; i++) {
                            var sk:Object = active[i];
                            if (sk == null) {
                                continue;
                            }
                            var baseMp:Number = Number(sk.mp || 0);
                            var reqMp:int = baseMp > 0 ? int(Math.round(baseMp * cmc)) : 0;
                            var enoughMp:Boolean = reqMp <= 0 || out.mp >= reqMp;
                            if (sk.isOK && !sk.skillLock && enoughMp && Player.SkillAvailable(String(i)) == 0) {
                                var needsTarget:Boolean = sk.tgt != "s" && sk.tgt != "f";
                                var potionEmpty:Boolean = sk.ref == "i1" && (sk.sArg1 == "" || potsLocked);
                                out.ready[i] = !sk.lock && !(needsTarget && !hasTgt) && !potionEmpty && !stunned;
                            }
                        }
                    }
                    if (withParty) {
                        out.party = cellPlayers(world);
                    }
                }
            }
            catch (e:Error) {
            }
            return out;
        }

        /** Whether an aura category stops every skill (Skua's `canAct`: stun, stone, paralyze, disable). */
        private static function isStunned(leaf:*):Boolean {
            if (leaf == null || leaf.auras == null) {
                return false;
            }
            for each (var aura:* in leaf.auras) {
                var category:String = aura != null && aura.cat != null ? String(aura.cat).replace(/\s+/g, "").toLowerCase() : "";
                if (category == "stun" || category == "stone" || category == "paralyze" || category == "disable" || category == "disabled") {
                    return true;
                }
            }
            return false;
        }

        /**
         * Auras keyed by the full name in lowercase, each `{rule, legacy, secsLeft}`: `rule` is
         * Skua's rule value (the larger of the HUD stack count and the summed values of the live
         * entries, an entry without a value counting 1), `legacy` today's number (the largest
         * `ceil(val)`, 1 without a positive value), `secsLeft` from the HUD end time (-1 for none).
         */
        private static function ruleAuras(leaf:*):Object {
            var map:Object = {};
            var count:int = 0;
            if (leaf == null) {
                return map;
            }
            var e:Object;
            if (leaf.auras != null) {
                for each (var a:* in leaf.auras) {
                    if (a == null || a.nam == null) {
                        continue;
                    }
                    var key:String = String(a.nam).toLowerCase();
                    if (key.length == 0) {
                        continue;
                    }
                    e = map[key];
                    if (e == null) {
                        if (count >= MAX_AURAS) {
                            continue;
                        }
                        e = {rule: 0, sum: 0, hud: 0, legacy: 0, secsLeft: -1};
                        map[key] = e;
                        count++;
                    }
                    var n:Number = parseFloat(a.val);
                    var lv:int = (!isNaN(n) && n > 0) ? int(Math.ceil(n)) : 1;
                    if (lv > e.legacy) {
                        e.legacy = lv;
                    }
                    if (a.e == 1) {
                        continue;
                    }
                    var val:Number = Number(a.val);
                    e.sum += (a.val == null || isNaN(val)) ? 1 : val;
                }
            }
            var hud:* = leaf.hudAuras;
            if (hud != null) {
                var tick:int = getTimer();
                for (var hn:String in hud) {
                    var h:* = hud[hn];
                    if (h == null) {
                        continue;
                    }
                    var hk:String = hn.toLowerCase();
                    e = map[hk];
                    if (e == null) {
                        if (count >= MAX_AURAS) {
                            continue;
                        }
                        e = {rule: 0, sum: 0, hud: 0, legacy: 0, secsLeft: -1};
                        map[hk] = e;
                        count++;
                    }
                    e.hud = Math.max(e.hud, int(h.n));
                    var end:Number = Number(h.end);
                    if (end > 0) {
                        e.secsLeft = Math.max(0, (end - tick) / 1000);
                    }
                }
            }
            var out:Object = {};
            for (var k:String in map) {
                e = map[k];
                out[k] = {rule: Math.max(e.hud, e.sum), legacy: e.legacy, secsLeft: e.secsLeft};
            }
            return out;
        }

        /** HP of every player in my cell, me included (Skua's party rule: `uoTree` by `strFrame`). */
        private static function cellPlayers(world:*):Array {
            var list:Array = [];
            if (world == null || world.uoTree == null) {
                return list;
            }
            var myFrame:String = String(world.strFrame || "").toLowerCase();
            for each (var uo:* in world.uoTree) {
                if (list.length >= MAX_AURAS) {
                    break;
                }
                if (uo == null || String(uo.strFrame || "") == "" || String(uo.strFrame).toLowerCase() != myFrame) {
                    continue;
                }
                list.push({hp: int(uo.intHP), maxHp: int(uo.intHPMax)});
            }
            return list;
        }
    }
}
