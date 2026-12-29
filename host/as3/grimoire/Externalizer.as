package grimoire {
	import flash.external.ExternalInterface;
	import grimlite.host.Main;
	import grimoire.game.*;

	/**
	 * Single registry for BeastQuest ExternalInterface callbacks.
	 * Exposes typed camelCase host helpers and the Caller reflection bridge.
	 */
	public class Externalizer {
		private static var callbacks:Array = [];

		public static function registerAll(host:Main):Array {
			callbacks = [];

			// Lifecycle & Auth
			bind("hostInfo", host.hostInfo);
			bind("loadClient", host.loadClient);
			bind("isLoggedIn", isLoggedIn);
			bind("IsAfk", isAfk);
			bind("username", host.username);
			bind("getPlayerState", host.getPlayerState);
			bind("login", host.login);
			bind("clickServer", host.clickServer);
			bind("logout", logout);
			bind("relogin", relogin);
			bind("resetServers", resetServers);
			bind("isTemporarilyKicked", isTemporarilyKicked);
			bind("areServersLoaded", areServersLoaded);
			bind("connectServer", connectServer);
			bind("loginMessage", loginMessage);

			// Options
			bind("setInfiniteRange", setInfiniteRange);
			bind("aggroMonsters", aggroMonsters);
			bind("setEnemyMagnet", host.setEnemyMagnet);
			bind("setLagKiller", setLagKiller);
			bind("setLagKillerImage", setLagKillerImage);
			bind("setHidePlayers", host.setHidePlayers);
			bind("setDisableAnimations", host.setDisableAnimations);
			bind("setSkipCutscenes", host.setSkipCutscenes);
			bind("setFPS", setFPS);
			bind("setWalkSpeed", host.setWalkSpeed);
			bind("setWalkSpeedOpt", host.setWalkSpeedOpt);

			// Map
			bind("joinMap", joinMap);
			bind("moveToCell", moveToCell);
			bind("walkTo", walkTo);
			bind("getPosition", getPosition);
			bind("setSpawnPoint", setSpawnPoint);
			bind("isMapLoading", isMapLoading);
			bind("getCells", getCells);
			bind("playersInMap", playersInMap);
			bind("getCellPlayers", getCellPlayers);
			bind("getPlayerCellPad", getPlayerCellPad);
			bind("goTo", goTo);

			// Combat
			bind("getCombatState", host.getCombatState);
			bind("getCooldowns", host.getCooldowns);
			bind("attackMonster", attackMonster);
			bind("attackMonsterByMonMapId", attackMonsterByMonMapId);
			bind("useSkill", useSkill);
			bind("forceUseSkill", forceUseSkill);
			bind("skillAvailable", skillAvailable);
			bind("cancelTarget", cancelTarget);
			bind("cancelAutoAttack", cancelAutoAttack);
			bind("rest", rest);
			bind("isMonsterAvailable", isMonsterAvailable);
			bind("isMonsterAvailableByMonMapId", isMonsterAvailableByMonMapId);
			bind("findHuntCell", findHuntCell);
			bind("hasTarget", hasTarget);
			bind("getTargetHealth", getTargetHealth);
			bind("getAurasValue", getAurasValue);
			bind("getMonstersInCell", getMonstersInCell);
			bind("getVisibleMonstersInCell", getVisibleMonstersInCell);

			// Inventory / Bank / Shop
			bind("hasItem", hasItem);
			bind("hasTempItem", hasTempItem);
			bind("hasBankItem", hasBankItem);
			bind("equipItem", equipItem);
			bind("equipPotion", equipPotion);
			bind("isEquipped", isEquipped);
			bind("loadShop", loadShop);
			bind("isShopLoaded", isShopLoaded);
			bind("buyItem", buyItem);
			bind("buyItemQty", buyItemQty);
			bind("buyItemQtyById", buyItemQtyById);
			bind("sellItem", sellItem);
			bind("sellItemQty", Shops.SellItemQty);
			bind("transferToBank", transferToBank);
			bind("transferToInv", transferToInv);
			bind("openBank", openBank);
			bind("getMapItem", getMapItem);
			bind("rejectDrop", rejectDrop);

			// Quests
			bind("loadQuest", loadQuest);
			bind("isQuestLoaded", isQuestLoaded);
			bind("isQuestCompletedOnce", isQuestCompletedOnce);
			bind("isQuestAvailable", isQuestAvailable);
			bind("acceptQuest", acceptQuest);
			bind("completeQuest", completeQuest);
			bind("isQuestInProgress", isQuestInProgress);
			bind("canCompleteQuest", canCompleteQuest);
			bind("getQuestValues", Quests.Values);

			// Reflection Bridge
			bind("getGameObject", Caller.getGameObject);
			bind("setGameObject", Caller.setGameObject);
			bind("callGameFunction", Caller.callGameFunction);
			bind("callGameFunction0", Caller.callGameFunction0);
			bind("isNull", Caller.isNull);

			return callbacks.concat();
		}

		public static function toBool(val:*):Boolean {
			return val == true || String(val).toLowerCase() == "true";
		}

		private static function bind(name:String, func:Function):void {
			callbacks.push(name);
			if (ExternalInterface.available) {
				ExternalInterface.addCallback(name, func);
			}
		}

		// ---- Auth ----

		private static function isLoggedIn():Boolean {
			return Player.IsLoggedIn() == Root.TrueString;
		}

		private static function isAfk():Boolean {
			return Player.IsAfk() == Root.TrueString;
		}

		// "true", or why the game could not log out (see Player.Logout).
		private static function logout():String {
			return Player.Logout();
		}

		private static function relogin():Boolean {
			return AutoRelogin.Login();
		}

		private static function resetServers():Boolean {
			return AutoRelogin.ResetServers();
		}

		private static function isTemporarilyKicked():Boolean {
			return AutoRelogin.IsTemporarilyKicked() == Root.TrueString;
		}

		private static function areServersLoaded():Boolean {
			return AutoRelogin.AreServersLoaded() == Root.TrueString;
		}

		/** What the game says about a refused login (see AutoRelogin.LoginMessage). */
		private static function loginMessage():String {
			return AutoRelogin.LoginMessage();
		}

		/** "connecting", "full", "offline" or "missing" (see AutoRelogin.Connect). */
		private static function connectServer(name:String):String {
			return AutoRelogin.Connect(name);
		}

		// ---- Options ----

		private static function setInfiniteRange(on:* = true):Boolean {
			Settings.SetInfiniteRange(toBool(on));
			return true;
		}

		private static function aggroMonsters():Boolean {
			Settings.SetProvokeMonsters();
			return true;
		}

		private static function setLagKiller(on:* = true):Boolean {
			Settings.SetLagKiller(toBool(on) ? "True" : "False");
			return true;
		}

		private static function setLagKillerImage(base64Data:String = ""):Boolean {
			Settings.SetLagKillerImage(base64Data);
			return true;
		}

		private static function setFPS(fps:* = 24):Boolean {
			Root.setFPS(String(fps));
			return true;
		}

		// ---- Map ----

		private static function joinMap(map:String, cell:String = "Enter", pad:String = "Spawn"):Boolean {
			Player.Join(map, cell, pad);
			return true;
		}

		private static function moveToCell(cell:String, pad:String = "Spawn"):Boolean {
			Player.Jump(cell, pad);
			return true;
		}

		private static function walkTo(x:int, y:int):Boolean {
			Player.WalkToPoint(String(x), String(y));
			return true;
		}

		private static function getPosition():String {
			return Player.Position();
		}
		private static function setSpawnPoint():Boolean {
			World.SetSpawnPoint();
			return true;
		}
		private static function isMapLoading():Boolean {
			return World.MapLoadComplete() != Root.TrueString;
		}
		private static function getCells():String {
			return World.GetCells();
		}
		private static function playersInMap():String {
			return World.PlayersInMap();
		}
		private static function getCellPlayers(username:String):Boolean {
			return World.GetCellPlayers(username) == Root.TrueString;
		}
		private static function getPlayerCellPad(username:String):String {
			return World.GetPlayerCellPad(username);
		}
		private static function goTo(username:String):Boolean {
			Player.GoTo(username);
			return true;
		}

		// ---- Combat ----

		private static function isMonsterAvailable(name:String = "*"):Boolean {
			return World.IsMonsterAvailable(name) == Root.TrueString;
		}

		private static function isMonsterAvailableByMonMapId(id:*):Boolean {
			return World.IsMonsterAvailableByMonMapID(String(id)) == Root.TrueString;
		}

		private static function findHuntCell(nameFilter:String = "*", mostMonstersOnly:Boolean = false):String {
			return World.FindHuntCell(nameFilter, mostMonstersOnly);
		}

		private static function attackMonster(name:String = "*"):Boolean {
			if (World.GetMonsterByName(name) == null)
				return false;
			Player.AttackMonster(name);
			return true;
		}

		private static function attackMonsterByMonMapId(id:*):Boolean {
			Player.AttackMonsterByMonMapId(String(id));
			return true;
		}

		private static function useSkill(index:String):Boolean {
			Player.UseSkill(index);
			return true;
		}
		private static function forceUseSkill(index:String):Boolean {
			Player.ForceUseSkill(index);
			return true;
		}
		private static function skillAvailable(index:String):int {
			return Player.SkillAvailable(index);
		}
		private static function rest(full:* = false):Boolean {
			Player.Rest();
			return true;
		}
		private static function hasTarget():Boolean {
			return Player.HasTarget() == Root.TrueString;
		}
		private static function getTargetHealth():int {
			return Player.GetTargetHealth();
		}
		private static function getMonstersInCell(cell:String = ""):String {
			return World.GetMonstersInCell(cell);
		}
		private static function getVisibleMonstersInCell():String {
			return World.GetVisibleMonstersInCell();
		}

		private static function getAurasValue(isSelf:*, auraName:String):int {
			return Player.GetAurasValue(toBool(isSelf) ? "true" : "false", auraName);
		}

		private static function cancelTarget():Boolean {
			Player.CancelTarget();
			Player.CancelTargetSelf();
			Player.CancelAutoAttack();
			return true;
		}

		private static function cancelAutoAttack():Boolean {
			Player.CancelAutoAttack();
			return true;
		}

		// ---- Inventory / Bank / Shop ----

		private static function hasItem(name:String, qty:int = 1):Boolean {
			return Inventory.HasItem(name, qty);
		}
		private static function hasTempItem(name:String, qty:int = 1):Boolean {
			return TempInventory.ItemIsInTemp(name, qty <= 0 ? "*" : String(qty)) == Root.TrueString;
		}
		private static function hasBankItem(name:String, qty:int = 1):Boolean {
			return Bank.HasItem(name, qty);
		}
		private static function isEquipped(name:String):Boolean {
			return Inventory.IsEquipped(name);
		}
		private static function loadShop(shopId:int):Boolean {
			Shops.Load(String(shopId));
			return true;
		}
		private static function isShopLoaded(shopId:int = 0):Boolean {
			return Shops.IsShopLoaded(shopId) == Root.TrueString;
		}
		private static function buyItem(shopId:int, name:String):Boolean {
			Shops.BuyItem(name);
			return true;
		}
		private static function buyItemQty(name:String, qty:int):Boolean {
			Shops.BuyItemQty(name, qty);
			return true;
		}
		private static function buyItemQtyById(qty:int, itemId:int, shopItemId:int):Boolean {
			Shops.BuyItemQtyById(qty, itemId, shopItemId);
			return true;
		}
		private static function sellItem(name:String):Boolean {
			Shops.SellItem(name);
			return true;
		}
		private static function transferToBank(name:String):Boolean {
			Bank.TransferToBank(name);
			return true;
		}
		private static function transferToInv(name:String):Boolean {
			Bank.TransferToInventory(name);
			return true;
		}
		private static function openBank():Boolean {
			Bank.Show();
			return true;
		}
		private static function getMapItem(id:int):Boolean {
			Player.GetMapItem(String(id));
			return true;
		}
		private static function rejectDrop(name:String, id:String):Boolean {
			World.RejectDrop(name, id);
			return true;
		}

		private static function equipItem(name:String):Boolean {
			var it:Object = Inventory.GetItemByName(name);
			if (it == null)
				return false;
			Player.Equip(String(it.ItemID));
			return true;
		}

		private static function equipPotion(itemId:String, desc:String, file:String, name:String):Boolean {
			Player.EquipPotion(itemId, desc, file, name);
			return true;
		}

		// ---- Quests ----

		private static function loadQuest(id:int):Boolean {
			Quests.Load(String(id));
			return true;
		}
		private static function isQuestLoaded(id:int):Boolean {
			return Quests.IsLoaded(id);
		}
		private static function isQuestCompletedOnce(id:int):Boolean {
			return Quests.IsCompletedOnce(id);
		}
		private static function isQuestAvailable(id:int):Boolean {
			return Quests.IsAvailable(String(id)) == Root.TrueString;
		}
		private static function acceptQuest(id:int):Boolean {
			Quests.Accept(String(id));
			return true;
		}
		private static function completeQuest(id:int, itemId:int = -1, qty:int = 1, special:Boolean = false):Boolean {
			Quests.Complete(String(id), qty, String(itemId), special ? "True" : "False");
			return true;
		}
		private static function isQuestInProgress(id:int):Boolean {
			return Quests.IsInProgress(String(id)) == Root.TrueString;
		}
		private static function canCompleteQuest(id:int):Boolean {
			return Quests.CanComplete(String(id)) == Root.TrueString;
		}
	}
}
