package grimoire.game
{
	import grimoire.Root;

	/**
	 * Player inventory item lookup and equip-status helpers.
	 */
	public class Inventory
	{
		// Game4000r10: the inventory and shop use FavStore.has(ItemID). The
		// store starts empty even before load(), so require a live character,
		// a loaded store and readable preferences before trusting a negative.
		public static function Favorites(onChange:Function):String
		{
			try
			{
				var av:* = Root.Game.world.myAvatar;
				var charId:int = int(av.objData.CharID);
				if (!Root.Game.sfc.isConnected || charId <= 0 || !(av.items is Array))
					return "null";
				var store:* = Root.GameDomain.getDefinition("liteAssets.draw.FavStore");
				if (!(store.version > 0)) return "null";
				if (watching !== store)
				{
					store.addListener(onChange);
					watching = store;
				}
				// load() can fail after clearing the store. Check the character's
				// backing list too. The game removes its key on the last unstar.
				var lists:* = Root.Game.litePreference.data.favs;
				if (lists != null && typeof lists != "object") return "null";
				var saved:* = lists == null ? null : lists[String(charId)];
				if (saved != null && !(saved is Array)) return "null";
				var marked:Object = {};
				for each (var key:* in saved)
				{
					if (int(key) <= 0) return "null";
					marked[int(key)] = true;
				}
				var flags:Object = {};
				for each (var item:* in av.items)
				{
					if (item == null) continue;
					var id:int = int(item.ItemID);
					if (id <= 0) continue;
					var flag:* = store.has(id);
					// A toggle notifies listeners before saving. A new star is
					// immediately known, but wait for agreement on an unstar.
					if (flag is Boolean && (flag || marked[id] !== true))
						flags[id] = flag;
				}
				return JSON.stringify(flags);
			}
			catch (e:Error) {}
			return "null";
		}

		private static var watching:* = null;

		public static function GetItemByName(name:String):Object
		{
			try
			{
				var lower:String = name.toLowerCase();
				for each (var item:Object in Root.Game.world.myAvatar.items)
				{
					if (item != null && String(item.sName || "").toLowerCase() == lower)
					{
						return item;
					}
				}
			}
			catch (e:Error) {}
			return null;
		}

		public static function HasItem(name:String, qty:int = 1):Boolean
		{
			var item:Object = GetItemByName(name);
			return item != null && (qty <= 0 || int(item.iQty || 1) >= qty);
		}

		public static function IsEquipped(name:String):Boolean
		{
			var item:Object = GetItemByName(name);
			return item != null && int(item.bEquip) == 1;
		}
	}
}
