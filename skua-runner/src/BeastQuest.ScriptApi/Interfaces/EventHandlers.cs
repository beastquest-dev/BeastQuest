namespace Skua.Core.Interfaces;

public delegate void ExtensionPacketEventHandler(dynamic packet);
public delegate bool ScriptStoppingHandler(Exception? exception);
public delegate void RunToAreaHandler(string zone);
public delegate void ItemDroppedHandler(ItemBase item, bool addedToInv, int quantityNow);
public delegate void AFKEventHandler();
public delegate void MapChangedEventHandler(string map);
public delegate void CellChangedEventHandler(string map, string cell, string pad);
public delegate void MonsterKilledEventHandler(int mapId);
public delegate void QuestTurnInEventHandler(int questId);
public delegate void FlashCallHandler(string function, params object[] args);
public delegate void LogoutEventHandler();
public delegate void QuestAcceptedEventHandler(int questId);
public delegate void TryBuyItemHandler(int shopId, int itemId, int shopItemId);
public delegate void ItemBoughtHandler(int charItemId);
public delegate void ItemSoldHandler(int charItemId, int sold, int left, int price, bool inAC);
public delegate void ItemAddedToBankHandler(ItemBase item, int quantityNow);
public delegate void CounterAttackHandler(bool faded);
