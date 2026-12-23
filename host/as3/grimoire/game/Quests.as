package grimoire.game
{
	import grimoire.Root;

	/**
	 * Quest loading, acceptance, validation, and turn-in (Grimlite-Li behavior parity).
	 */
	public class Quests
	{
		public static function Load(id:String):void
		{
			try
			{
				Root.Game.world.showQuests([id], "q");
			}
			catch (e:Error) {}
		}

		public static function Accept(id:String):void
		{
			try
			{
				Root.Game.world.acceptQuest(parseInt(id));
			}
			catch (e:Error) {}
		}

		public static function Complete(id:String, qty:int = 1, itemID:String = "-1", special:String = "False"):void
		{
			try
			{
				var qid:int = parseInt(id);
				var turnIns:int = qty;
				if (turnIns < 0 && Root.Game.world.maximumQuestTurnIns is Function)
				{
					turnIns = int(Root.Game.world.maximumQuestTurnIns(qid));
				}
				if (turnIns < 1)
				{
					turnIns = 1;
				}
				Root.Game.world.tryQuestComplete(qid, parseInt(itemID), special == "True", turnIns);
			}
			catch (e:Error) {}
		}

		public static function IsLoaded(id:int):Boolean
		{
			try
			{
				return Root.Game.world.questTree != null && Root.Game.world.questTree[id] != null;
			}
			catch (e:Error) {}
			return false;
		}

		public static function IsCompletedOnce(id:int):Boolean
		{
			try
			{
				var q:* = Root.Game.world.questTree[id];
				if (q != null && int(q.bOnce) == 1 && int(q.iSlot) > 0)
				{
					return int(Root.Game.world.getQuestValue(int(q.iSlot))) >= int(q.iValue);
				}
			}
			catch (e:Error) {}
			return false;
		}

		public static function IsInProgress(id:String):String
		{
			try
			{
				return Root.Game.world.isQuestInProgress(parseInt(id)) ? Root.TrueString : Root.FalseString;
			}
			catch (e:Error) {}
			return Root.FalseString;
		}

		public static function IsAvailable(id:String):String
		{
			try
			{
				return getValidationError(parseInt(id)) == "" ? Root.TrueString : Root.FalseString;
			}
			catch (e:Error) {}
			return Root.FalseString;
		}

		public static function CanComplete(id:String):String
		{
			try
			{
				var qid:int = parseInt(id);
				return Root.Game.world.canTurnInQuest(qid) && getValidationError(qid) == ""
					? Root.TrueString : Root.FalseString;
			}
			catch (e:Error) {}
			return Root.FalseString;
		}

		private static function hasRequiredItems(q:Object):Boolean
		{
			if (q.reqd != null && q.reqd.length > 0)
			{
				for each (var req:* in q.reqd)
				{
					var owned:* = Root.Game.world.invTree[int(req.ItemID)];
					if (owned == null || int(owned.iQty) < int(req.iQty))
					{
						return false;
					}
				}
			}
			return true;
		}

		/**
		 * Everything a script helper asks about each quest, in one call: `{"<id>": {loaded,
		 * in_progress, can_complete, completed_once, unlocked, daily_done, available, max_turnins}}`.
		 * Reads only; sends nothing to the server.
		 */
		public static function Values(ids:String):String
		{
			var out:Object = {};
			for each (var raw:String in String(ids || "").split(","))
			{
				var qid:int = parseInt(raw);
				if (isNaN(qid) || qid <= 0)
				{
					continue;
				}
				var v:Object = {loaded: false, in_progress: false, can_complete: false, completed_once: false,
					unlocked: false, daily_done: false, available: false, max_turnins: 1};
				try
				{
					var w:* = Root.Game.world;
					v.in_progress = w.isQuestInProgress(qid) == true;
					var q:* = w.questTree != null ? w.questTree[qid] : null;
					if (q != null)
					{
						v.loaded = true;
						var slot:int = int(q.iSlot);
						var slotValue:int = slot >= 0 ? int(w.getQuestValue(slot)) : 0;
						v.unlocked = slot < 0 || slotValue >= int(q.iValue) - 1;
						v.completed_once = slot < 0 || slotValue >= int(q.iValue);
						v.daily_done = q.sField != null && int(w.getAchievement(q.sField, q.iIndex)) > 0;
						v.available = getValidationError(qid) == "";
						v.can_complete = w.canTurnInQuest(qid) == true && v.available;
						if (w.maximumQuestTurnIns is Function)
						{
							v.max_turnins = Math.max(1, int(w.maximumQuestTurnIns(qid)));
						}
					}
				}
				catch (e:Error) {}
				out[String(qid)] = v;
			}
			return JSON.stringify(out);
		}

		private static function getValidationError(qid:int):String
		{
			var q:Object = Root.Game.world.questTree[qid];
			if (q == null)
			{
				return "Quest not loaded.";
			}
			if (q.sField != null && Root.Game.world.getAchievement(q.sField, q.iIndex) != 0)
			{
				return q.sField == "im0" ? "Monthly limit reached." : "Daily limit reached.";
			}
			if (q.bUpg == 1 && !Root.Game.world.myAvatar.isUpgraded())
			{
				return "Upgrade required.";
			}
			if (q.iSlot >= 0 && Root.Game.world.getQuestValue(q.iSlot) < q.iValue - 1)
			{
				return "Quest locked.";
			}
			if (q.iLvl > Root.Game.world.myAvatar.objData.intLevel)
			{
				return "Level requirement not met.";
			}
			if (q.iClass > 0 && Root.Game.world.myAvatar.getCPByID(q.iClass) < q.iReqCP)
			{
				return "Class rank requirement not met.";
			}
			if (q.FactionID > 1 && Root.Game.world.myAvatar.getRep(q.FactionID) < q.iReqRep)
			{
				return "Reputation requirement not met.";
			}
			if (q.reqd != null && !hasRequiredItems(q))
			{
				return "Missing required items.";
			}
			return "";
		}
	}
}
