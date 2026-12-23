package grimoire.game
{
	import grimoire.Root;

	/**
	 * Auto-relogin helpers for detecting kicks, logging in, and connecting to a server.
	 */
	public class AutoRelogin
	{
		public static function IsTemporarilyKicked():String
		{
			try
			{
				return (Root.Game.mcLogin != null &&
					Root.Game.mcLogin.btnLogin != null &&
					Root.Game.mcLogin.btnLogin.visible == false) ? Root.TrueString : Root.FalseString;
			}
			catch (e:Error) {}
			return Root.FalseString;
		}

		public static function ResetServers():Boolean
		{
			try
			{
				if (Root.Game != null && Root.Game.serialCmd != null)
				{
					Root.Game.serialCmd.servers = [];
					return true;
				}
			}
			catch (e:Error) {}
			return false;
		}

		public static function Login():Boolean
		{
			var u:String = Root.Username;
			var p:String = Root.Password;
			if ((u == null || u.length == 0 || p == null || p.length == 0) &&
				Root.Game != null && Root.Game.mcLogin != null)
			{
				try
				{
					if (Root.Game.mcLogin.ni != null && Root.Game.mcLogin.pi != null)
					{
						var ni:String = String(Root.Game.mcLogin.ni.text || "");
						var pi:String = String(Root.Game.mcLogin.pi.text || "");
						if (ni.length > 0 && pi.length > 0)
						{
							u = ni;
							p = pi;
						}
					}
				}
				catch (e:Error) {}
			}
			return FixLogin(u, p);
		}

		public static function FixLogin(username:String, password:String):Boolean
		{
			if (username == null || username.length == 0 || password == null || password.length == 0)
			{
				return false;
			}
			try
			{
				if (Root.Game != null && Root.Game.mcLogin == null)
				{
					Root.Game.gotoAndPlay("Login");
				}
			}
			catch (e:Error) {}
			try
			{
				Root.Username = username;
				Root.Password = password;
				Root.Game.login(username, password);
				return true;
			}
			catch (e:Error) {}
			return false;
		}

		/**
		 * Where the game shows why a login was refused: the part of the screen that must be up
		 * (empty: none), and the text. All unconfirmed against the live game: this is the one
		 * place to correct or add a path. A path that is not there reads as no text.
		 */
		private static const LOGIN_MESSAGES:Array = [
			["mcConnDetail", "mcConnDetail.txtDetail.text"],
			["mcLogin", "mcLogin.warning.text"],
			["", "objLogin.sMsg"]
		];
		private static const LOGIN_MESSAGE_MAX:int = 300;

		/**
		 * The message the game shows about a login, one line per place, at most 300 characters.
		 * Text only: never the login form, the account name or the login reply.
		 */
		public static function LoginMessage():String
		{
			var lines:Array = [];
			for each (var place:Array in LOGIN_MESSAGES)
			{
				try
				{
					if (place[0] != "" && Walk(place[0]).stage == null)
					{
						continue;
					}
					var text:* = Walk(place[1]);
					if (text is String && text.length > 0 && lines.indexOf(text) < 0)
					{
						lines.push(text);
					}
				}
				catch (e:Error) {}
			}
			return lines.join("\n").substr(0, LOGIN_MESSAGE_MAX);
		}

		private static function Walk(path:String):*
		{
			var at:* = Root.Game;
			for each (var part:String in path.split("."))
			{
				at = at[part];
			}
			return at;
		}

		public static function AreServersLoaded():String
		{
			try
			{
				if (Root.Game.serialCmd != null && Root.Game.serialCmd.servers != null)
				{
					return (Root.Game.serialCmd.servers.length > 0) ? Root.TrueString : Root.FalseString;
				}
			}
			catch (e:Error) {}
			return Root.FalseString;
		}

		/**
		 * Server list fields, as community clients read them from the list the game server sends.
		 * Unconfirmed against the live game: this is the one place to correct a name.
		 */
		private static const SERVER_NAME:String = "sName";
		private static const SERVER_IP:String = "sIP";
		private static const SERVER_PORT:String = "iPort";
		private static const SERVER_ONLINE:String = "bOnline";
		private static const SERVER_COUNT:String = "iCount";
		private static const SERVER_CAPACITY:String = "iMax";
		private static const SERVER_CHAT:String = "iChat";

		/**
		 * Joins the named server as the server list reports it. Nothing in the list or the entry is
		 * changed: a full server is reported as full. Answers "connecting", or "full", "offline" or
		 * "missing" without joining, and the app's recovery rules decide what happens next.
		 * A name not in the list is "missing": no other server is joined in its place.
		 */
		public static function Connect(name:String):String
		{
			try
			{
				var wanted:String = name != null ? name.toLowerCase() : "";
				var matched:Object = null;
				for each (var server:Object in Root.Game.serialCmd.servers)
				{
					if (server[SERVER_NAME] == name)
					{
						matched = server;
						break;
					}
					if (matched == null && String(server[SERVER_NAME]).toLowerCase() == wanted)
					{
						matched = server;
					}
				}
				if (matched == null)
				{
					return "missing";
				}
				var state:String = ServerState(matched);
				if (state != "open")
				{
					return state;
				}
				Root.Game.objServerInfo = matched;
				Root.Game.chatF.iChat = matched[SERVER_CHAT];
				Root.Game.connectTo(matched[SERVER_IP], matched[SERVER_PORT]);
				return "connecting";
			}
			catch (e:Error) {}
			return "missing";
		}

		/** "offline", "full" or "open" for one server list entry, read as the server sent it. */
		public static function ServerState(server:Object):String
		{
			var online:* = server[SERVER_ONLINE];
			if (online != null && !(online == true || String(online) == "1" || String(online).toLowerCase() == "true"))
			{
				return "offline";
			}
			var count:Number = Number(server[SERVER_COUNT]);
			var capacity:Number = Number(server[SERVER_CAPACITY]);
			if (!isNaN(count) && !isNaN(capacity) && capacity > 0 && count >= capacity)
			{
				return "full";
			}
			return "open";
		}
	}
}
