package grimoire.game
{
	import flash.display.DisplayObject;
	import flash.display.DisplayObjectContainer;
	import flash.display.Loader;
	import flash.display.Sprite;
	import flash.events.Event;
	import flash.events.IOErrorEvent;
	import flash.external.ExternalInterface;
	import flash.system.ApplicationDomain;
	import flash.system.LoaderContext;
	import flash.utils.ByteArray;
	import flash.utils.Dictionary;
	import grimoire.Root;

	/**
	 * Runtime client toggles (Infinite Range, Provoke, Enemy Magnet, Lag Killer + Custom Wallpaper, Skip Cutscenes, Hide Players, Disable FX/Animations).
	 */
	public class Settings
	{
		private static var lagEnabled:Boolean = false;
		private static var lagBg:Sprite = null;
		private static var lagLoader:Loader = null;
		private static var lagHasImage:Boolean = false;
		private static var savedFX:Dictionary = new Dictionary(true);

		/** The largest wallpaper loaded; the app sends a 960x550 JPEG of a few hundred KB. Same cap as MAX_WALLPAPER_BYTES in the app. */
		private static const MAX_WALLPAPER_BYTES:int = 8 * 1024 * 1024;

		private static const INFINITE_RANGE:int = 20000;
		/** Each skill whose range was changed, and the range the game gave it. */
		private static var savedRanges:Dictionary = new Dictionary(true);

		/** On: every skill reaches any target in the cell. Off: every changed skill gets its own range back. */
		public static function SetInfiniteRange(enabled:Boolean = true):void
		{
			if (!enabled)
			{
				restoreRanges();
				return;
			}
			try
			{
				var active:Array = Root.Game.world.actions.active;
				if (active != null)
				{
					for (var i:int = 0; i < active.length; i++)
					{
						// Called again while on: a range already changed is not the game's own.
						if (active[i] != null && active[i].range != INFINITE_RANGE)
						{
							savedRanges[active[i]] = active[i].range;
							active[i].range = INFINITE_RANGE;
						}
					}
				}
			}
			catch (e:Error) {}
		}

		private static function restoreRanges():void
		{
			for (var skill:* in savedRanges)
			{
				try
				{
					// A range the game has set since then is the game's.
					if (skill.range == INFINITE_RANGE)
					{
						skill.range = savedRanges[skill];
					}
				}
				catch (e:Error) {}
			}
			savedRanges = new Dictionary(true);
		}

		public static function SetProvokeMonsters():void
		{
			try
			{
				Root.Game.world.aggroAllMon();
			}
			catch (e:Error) {}
		}

		public static function SetEnemyMagnet():void
		{
			try
			{
				var target:* = Root.Game.world.myAvatar.target;
				var me:* = Root.Game.world.myAvatar.pMC;
				if (target != null && target.pMC != null && me != null)
				{
					target.pMC.x = me.x;
					target.pMC.y = me.y;
				}
			}
			catch (e:Error) {}
		}

		public static function SetLagKiller(state:String):void
		{
			try
			{
				lagEnabled = !(state == "False" || state == "false");
				if (Root.Game != null && Root.Game.world != null)
				{
					Root.Game.world.visible = !lagEnabled;
				}
				syncLagBg();
			}
			catch (e:Error) {}
		}

		/**
		 * Loads a custom PNG, JPEG or GIF wallpaper (base64-encoded) shown behind AQW's UI whenever Lag Killer is ON.
		 * Pass an empty string to clear the wallpaper and return to plain black.
		 * Anything that is not a PNG, JPEG or GIF by its first bytes (a Flash movie above all) is refused
		 * and never loaded, and a picture loads into an application domain of its own with code import off.
		 */
		public static function SetLagKillerImage(base64Data:String):void
		{
			try
			{
				if (lagBg == null)
				{
					lagBg = new Sprite();
					lagBg.mouseEnabled = false;
					lagBg.mouseChildren = false;
				}
				while (lagBg.numChildren > 0)
				{
					lagBg.removeChildAt(0);
				}
				lagLoader = null;
				lagHasImage = false;

				if (base64Data == null || base64Data.length == 0)
				{
					syncLagBg();
					return;
				}

				var bytes:ByteArray = decodeBase64(base64Data);
				if (bytes.length == 0)
				{
					syncLagBg();
					return;
				}
				if (PictureKind(bytes) == null)
				{
					report("[LagKiller] The wallpaper is not a PNG, JPEG or GIF picture, so it was not loaded.");
					syncLagBg();
					return;
				}
				if (bytes.length > MAX_WALLPAPER_BYTES)
				{
					report("[LagKiller] The wallpaper is larger than 8 MB, so it was not loaded.");
					syncLagBg();
					return;
				}

				lagLoader = new Loader();
				lagLoader.contentLoaderInfo.addEventListener(Event.COMPLETE, onLagImageLoaded);
				lagLoader.contentLoaderInfo.addEventListener(IOErrorEvent.IO_ERROR, onLagImageError);
				// A fresh domain under the system one: even a file that got past the check above could
				// reach none of this SWF's classes or the game's, and code import is off.
				var context:LoaderContext = new LoaderContext(false, new ApplicationDomain(null));
				context.allowCodeImport = false;
				lagLoader.loadBytes(bytes, context);
			}
			catch (e:Error) {}
		}

		private static function onLagImageLoaded(event:Event):void
		{
			try
			{
				if (lagBg == null || lagLoader == null)
				{
					return;
				}
				while (lagBg.numChildren > 0)
				{
					lagBg.removeChildAt(0);
				}

				var content:DisplayObject = lagLoader.content;
				var stageW:Number = 960;
				var stageH:Number = 550;
				if (content != null && content.width > 0 && content.height > 0)
				{
					var scaleX:Number = stageW / content.width;
					var scaleY:Number = stageH / content.height;
					var scale:Number = scaleX > scaleY ? scaleX : scaleY;
					content.scaleX = scale;
					content.scaleY = scale;
					content.x = (stageW - content.width) * 0.5;
					content.y = (stageH - content.height) * 0.5;
				}
				lagBg.addChild(lagLoader);
				lagHasImage = true;
				syncLagBg();
			}
			catch (e:Error) {}
		}

		private static function onLagImageError(event:IOErrorEvent):void
		{
			lagHasImage = false;
			syncLagBg();
		}

		private static function syncLagBg():void
		{
			try
			{
				if (lagBg == null)
				{
					return;
				}
				if (Root.Game != null && Root.Game is DisplayObjectContainer && Root.Game.world != null)
				{
					var container:DisplayObjectContainer = DisplayObjectContainer(Root.Game);
					var worldObj:DisplayObject = DisplayObject(Root.Game.world);
					if (worldObj.parent == container)
					{
						var worldIdx:int = container.getChildIndex(worldObj);
						if (lagBg.parent != container)
						{
							container.addChildAt(lagBg, worldIdx);
						}
						else
						{
							var curIdx:int = container.getChildIndex(lagBg);
							if (curIdx > worldIdx)
							{
								container.setChildIndex(lagBg, worldIdx);
							}
						}
					}
				}
				lagBg.visible = lagEnabled && lagHasImage;
			}
			catch (e:Error) {}
		}

		/**
		 * "PNG", "JPEG" or "GIF" when the first bytes say so (89 50 4E 47 0D 0A 1A 0A, FF D8 FF,
		 * GIF87a or GIF89a), else null. The app makes the same check before it sends the bytes
		 * (picture_kind in bot/src/engine/options.rs).
		 */
		public static function PictureKind(bytes:ByteArray):String
		{
			var png:Array = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
			if (startsWith(bytes, png))
			{
				return "PNG";
			}
			if (startsWith(bytes, [0xFF, 0xD8, 0xFF]))
			{
				return "JPEG";
			}
			if (startsWith(bytes, [0x47, 0x49, 0x46, 0x38, 0x37, 0x61]) || startsWith(bytes, [0x47, 0x49, 0x46, 0x38, 0x39, 0x61]))
			{
				return "GIF";
			}
			return null;
		}

		private static function startsWith(bytes:ByteArray, sig:Array):Boolean
		{
			if (bytes.length < sig.length)
			{
				return false;
			}
			for (var i:int = 0; i < sig.length; i++)
			{
				if (bytes[i] != sig[i])
				{
					return false;
				}
			}
			return true;
		}

		/** One line to the app's Debug log. */
		private static function report(text:String):void
		{
			try
			{
				if (ExternalInterface.available)
				{
					ExternalInterface.call("debug", text);
				}
			}
			catch (e:Error) {}
		}

		private static function decodeBase64(data:String):ByteArray
		{
			var out:ByteArray = new ByteArray();
			var alphabet:String = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
			var buf:int = 0;
			var bits:int = 0;
			var len:int = data.length;
			for (var i:int = 0; i < len; i++)
			{
				var ch:String = data.charAt(i);
				if (ch == "=")
				{
					break;
				}
				var val:int = alphabet.indexOf(ch);
				if (val < 0)
				{
					continue;
				}
				buf = (buf << 6) | val;
				bits += 6;
				if (bits >= 8)
				{
					bits -= 8;
					out.writeByte((buf >> bits) & 0xFF);
				}
			}
			out.position = 0;
			return out;
		}

		public static function SetSkipCutscenes():void
		{
			try
			{
				if (Root.Game.mcExtSWF != null && Root.Game.mcExtSWF.numChildren > 0)
				{
					while (Root.Game.mcExtSWF.numChildren > 0)
					{
						Root.Game.mcExtSWF.removeChildAt(0);
					}
					Root.Game.world.visible = true;
					if (Root.Game.showInterface is Function)
					{
						Root.Game.showInterface();
					}
				}
			}
			catch (e:Error) {}
		}

		public static function SetHidePlayers(enabled:Boolean, flushPref:Boolean = true):void
		{
			try
			{
				if (Root.Game == null || Root.Game.world == null)
				{
					return;
				}
				if (Root.Game.litePreference != null && Root.Game.litePreference.data != null)
				{
					Root.Game.litePreference.data.bHidePlayers = enabled;
					if (flushPref)
					{
						Root.Game.litePreference.flush();
					}
				}
				for each (var player:Object in Root.Game.world.avatars)
				{
					if (player != null && player.pMC != null && !player.isMyAvatar)
					{
						if (player.pMC.mcChar != null)
						{
							player.pMC.mcChar.visible = !enabled;
						}
						if (player.pMC.pname != null)
						{
							player.pMC.pname.visible = true;
						}
						if (player.pMC.shadow != null)
						{
							player.pMC.shadow.visible = true;
						}
					}
				}
			}
			catch (e:Error) {}
		}

		public static function SetDisableAnimations(enabled:Boolean):void
		{
			if (!enabled)
			{
				try
				{
					for (var mc:* in savedFX)
					{
						if (mc != null && mc.spFX == null)
						{
							mc.spFX = savedFX[mc];
						}
					}
					savedFX = new Dictionary(true);
				}
				catch (e:Error) {}
			}
		}

		public static function DisableAnimationsFrame():void
		{
			try
			{
				var avatars:Object = Root.Game.world.avatars;
				for (var key:String in avatars)
				{
					var av:* = avatars[key];
					if (av != null && av.pMC != null)
					{
						if (av.pMC.spFX != null)
						{
							savedFX[av.pMC] = av.pMC.spFX;
							av.pMC.spFX = null;
						}
						if (av.pMC.mcChar != null)
						{
							av.pMC.mcChar.gotoAndStop("Idle");
						}
					}
				}
			}
			catch (e:Error) {}
		}
	}
}
