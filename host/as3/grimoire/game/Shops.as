package grimoire.game
{
	import grimoire.Root;

	/**
	 * Shop loading, buying (single / quantity / by ID), and selling.
	 */
	public class Shops
	{
		public static function Load(id:String):void
		{
			try
			{
				Root.Game.world.sendLoadShopRequest(parseInt(id));
			}
			catch (e:Error) {}
		}

		public static function IsShopLoaded(shopId:int = 0):String
		{
			try
			{
				var info:* = Root.Game.world.shopinfo;
				if (info != null && info.items != null && info.items.length > 0)
				{
					if (shopId <= 0 || int(info.ShopID) == shopId)
					{
						return Root.TrueString;
					}
				}
			}
			catch (e:Error) {}
			return Root.FalseString;
		}

		public static function BuyItem(name:String):void
		{
			try
			{
				var item:Object = getShopItem(name.toLowerCase());
				if (item != null)
				{
					Root.Game.world.sendBuyItemRequest(item);
				}
			}
			catch (e:Error) {}
		}

		public static function BuyItemQty(name:String, qty:int):void
		{
			buyWithQty(getShopItem(name.toLowerCase()), qty);
		}

		public static function BuyItemQtyById(qty:int, itemId:int, shopItemId:int):void
		{
			buyWithQty(getShopItemById(itemId, shopItemId), qty);
		}

		public static function SellItem(name:String):void
		{
			try
			{
				var item:Object = Inventory.GetItemByName(name);
				if (item != null)
				{
					Root.Game.world.sendSellItemRequest(item);
				}
			}
			catch (e:Error) {}
		}

		// Separate callback: an older host must never ignore the extra argument
		// and run SellItem. Validate before AS3 can coerce or wrap a number.
		public static function SellItemQty(name:String, qty:*):String
		{
			if (!(qty is Number) || qty !== int(qty) || qty < 1) return "invalid quantity";
			try
			{
				var world:* = Root.Game.world;
				var items:Array = world.myAvatar.items as Array;
				if (items == null || !(world.sendSellItemRequestWithQuantity is Function))
					return "unsupported";
				var selected:Object = null;
				var lower:String = name.toLowerCase();
				for each (var item:Object in items)
				{
					if (item == null || item.sName == null || String(item.sName).toLowerCase() != lower) continue;
					if (selected != null) return "ambiguous name";
					selected = item;
				}
				if (selected == null) return "not found";
				if (!(selected.iQty is Number || selected.iQty is String)) return "unsupported";
				var available:Number = Number(selected.iQty);
				var charItemId:Number = Number(selected.CharItemID);
				if (!(available > 0) || available != int(available) ||
					!(charItemId > 0) || charItemId > 9007199254740991 || charItemId != Math.floor(charItemId) ||
					int(selected.ItemID) <= 0) return "unsupported";
				if (qty > available) return "not enough";
				// The game silently ignores a pending sale or a cooldown. Only
				// pendSet after sendXtMessage creates a new pending request.
				var previous:* = world.pend.sellItem;
				world.sendSellItemRequestWithQuantity({accept: 1, iQty: qty, iSel: selected});
				if (world.pend.sellItem == null || world.pend.sellItem === previous) return "busy";
				return "sent:" + charItemId;
			}
			catch (e:Error) {}
			return "unsupported";
		}

		private static function buyWithQty(item:Object, qty:int):void
		{
			if (item == null)
			{
				return;
			}
			try
			{
				Root.Game.world.sendBuyItemRequestWithQuantity({
					accept: 1,
					iQty: qty,
					iSel: item
				});
			}
			catch (e:Error) {}
		}

		private static function getShopItem(lowerName:String):Object
		{
			try
			{
				var items:Array = Root.Game.world.shopinfo.items;
				for (var i:int = 0; i < items.length; i++)
				{
					var item:Object = items[i];
					if (item != null && String(item.sName || "").toLowerCase() == lowerName)
					{
						return item;
					}
				}
			}
			catch (e:Error) {}
			return null;
		}

		private static function getShopItemById(itemId:int, shopItemId:int):Object
		{
			try
			{
				var items:Array = Root.Game.world.shopinfo.items;
				for (var i:int = 0; i < items.length; i++)
				{
					var item:Object = items[i];
					if (item != null && int(item.ItemID) == itemId && (shopItemId <= 0 || int(item.ShopItemID) == shopItemId))
					{
						return item;
					}
				}
			}
			catch (e:Error) {}
			return null;
		}
	}
}
