package grimlite.host {
    import flash.display.DisplayObject;
    import flash.display.DisplayObjectContainer;
    import flash.display.Loader;
    import flash.display.MovieClip;
    import flash.display.Stage;
    import flash.display.StageScaleMode;
    import flash.events.ErrorEvent;
    import flash.events.Event;
    import flash.events.IOErrorEvent;
    import flash.events.MouseEvent;
    import flash.events.SecurityErrorEvent;
    import flash.events.UncaughtErrorEvent;
    import flash.external.ExternalInterface;
    import flash.net.URLLoader;
    import flash.net.URLRequest;
    import flash.system.Security;
    import flash.utils.setTimeout;
    import grimoire.Externalizer;
    import grimoire.Root;
    import grimoire.game.Inventory;
    import grimoire.game.Player;
    import grimoire.game.Settings;

    /**
     * BeastQuest host SWF entry point for Ruffle.
     * Loads AQW's `Game.swf`, populates `grimoire.Root`, runs the host frame loop,
     * and registers all BeastQuest callbacks via `grimoire.Externalizer`.
     */
    public class Main extends MovieClip {
        private static const VERSION:int = 4;
        /**
         * The one outside host granted script access to this SWF: the game's own server, which
         * serves Game.swf (loaded below without a LoaderContext, so it lands in that host's
         * security domain) and the game files it loads. Game.swf works on the stage this SWF owns,
         * which needs this grant in a Flash Player. Ruffle, which runs the game here, does not
         * enforce allowDomain at all (its Security.allowDomain is a stub), so in this app the
         * grant changes nothing; it is named rather than "*" so no other domain is ever trusted.
         * Whether the live game loads code from any other host is unconfirmed against the live
         * game; this is the one place to add one.
         */
        private static const GAME_HOST:String = "game.aq.com";
        private static const GAME_URL:String = "https://" + GAME_HOST + "/game/";
        private static const TITLE:String = '<font color="#F2A93B">BeastQuest</font>';
        private static const VERSION_TRIES:int = 3;

        private var stageRef:Stage;
        private var loading:Boolean = false;
        private var versionTries:int = 0;
        private var vars:Object;
        private var loader:Loader;
        private var game:*;
        private var paramsSet:Boolean = false;
        private var callbacks:Array = [];

        private var optDisableAnimations:Boolean = false;
        private var hasReportedHidePlayers:Boolean = false;
        private var lastReportedHidePlayers:Boolean = false;
        private var optSkipCutscenes:Boolean = false;
        private var optEnemyMagnet:Boolean = false;
        private var optWalkSpeedEnabled:Boolean = false;
        private var optWalkSpeed:int = 8;
        private var stateFrameCounter:int = 0;
        private var optFrameCounter:int = 0;
        private var lastPlayerState:Object = null;
        private var lastFavorites:String = null;

        public function Main() {
            super();
            if (stage != null) {
                start();
            }
            else {
                addEventListener(Event.ADDED_TO_STAGE, onAddedToStage);
            }
        }

        private function onAddedToStage(event:Event):void {
            removeEventListener(Event.ADDED_TO_STAGE, onAddedToStage);
            start();
        }

        private function start():void {
            stageRef = stage;
            Root.StageRef = stage;
            try {
                Security.allowDomain(GAME_HOST);
            }
            catch (e:Error) {
            }

            patchTrim();
            loaderInfo.uncaughtErrorEvents.addEventListener(UncaughtErrorEvent.UNCAUGHT_ERROR, onUncaughtError);

            callbacks = Externalizer.registerAll(this);

            callHost("requestLoadGame", []);
            setTimeout(function():void {
                    if (!loading && game == null) {
                        loadClient();
                    }
                }, 150);
        }

        private static function patchTrim():void {
            var proto:Object = String.prototype;
            proto.trim = function():String {
                return String(this).replace(/^\s+|\s+$/g, "");
            };
            proto.setPropertyIsEnumerable("trim", false);
        }

        private function callHost(name:String, args:Array):void {
            if (ExternalInterface.available) {
                ExternalInterface.call.apply(ExternalInterface, [name].concat(args));
            }
        }

        private function onUncaughtError(event:UncaughtErrorEvent):void {
            event.preventDefault();
            var msg:String = (event.error is Error) ? Error(event.error).message : String(event.error);
            callHost("debug", ["[AS3 Error] " + msg]);
        }

        // ---- Host Info & Client Loading ----

        public function hostInfo():String {
            return JSON.stringify({
                        name: "grimlite-ri",
                        version: VERSION,
                        base: "grimlite-ri-swf",
                        callbacks: callbacks
                    });
        }

        public function loadClient(frameRate:* = undefined):void {
            var fps:Number = Number(frameRate);
            if (fps > 0 && stageRef != null) {
                stageRef.frameRate = fps;
            }
            if (loading) {
                return;
            }
            loading = true;
            fetchVersion();
            callHost("pre-load", []);
        }

        private function fetchVersion():void {
            versionTries++;
            var fetch:URLLoader = new URLLoader();
            fetch.addEventListener(Event.COMPLETE, onVersion);
            fetch.addEventListener(IOErrorEvent.IO_ERROR, onVersionFailed);
            fetch.addEventListener(SecurityErrorEvent.SECURITY_ERROR, onVersionFailed);
            fetch.load(new URLRequest(GAME_URL + "api/data/gameversion"));
        }

        private function onVersionFailed(event:ErrorEvent):void {
            if (versionTries < VERSION_TRIES) {
                callHost("debug", ["Retrying gameversion: " + event.text]);
                setTimeout(fetchVersion, 2000);
            }
            else {
                callHost("debug", ["Failed to fetch gameversion: " + event.text]);
                loading = false;
            }
        }

        private function onVersion(event:Event):void {
            try {
                vars = JSON.parse(String(URLLoader(event.target).data));
            }
            catch (e:Error) {
                callHost("debug", ["Invalid gameversion JSON: " + e.message]);
                loading = false;
                return;
            }
            loader = new Loader();
            loader.contentLoaderInfo.addEventListener(Event.INIT, onClientInit);
            loader.contentLoaderInfo.addEventListener(Event.COMPLETE, onClientLoaded);
            loader.contentLoaderInfo.addEventListener(IOErrorEvent.IO_ERROR, onClientFailed);
            loader.load(new URLRequest(GAME_URL + "gamefiles/" + vars.sFile + "?ver=" + Math.random()));
        }

        private function onClientFailed(event:IOErrorEvent):void {
            callHost("debug", ["Failed to load Game.swf: " + event.text]);
            loading = false;
        }

        private function bindGameContent():void {
            game = loader.content;
            Root.Game = game;
            Root.GameDomain = loader.contentLoaderInfo.applicationDomain;
        }

        private function onClientInit(event:Event):void {
            bindGameContent();
            setParams();
        }

        private function setParams():void {
            if (game == null || game.params == null) {
                return;
            }
            var params:Object = game.params;
            params.vars = vars;
            params.sURL = GAME_URL;
            // BeastQuest: show the game's own release title and background.
            params.sBG = (vars != null && vars.sBG) ? vars.sBG : "Generic2.swf";
            params.sTitle = (vars != null && vars.sTitle) ? vars.sTitle : TITLE;
            params.isEU = false;
            params.loginURL = GAME_URL + "api/login/now";
            paramsSet = true;
        }

        private function onClientLoaded(event:Event):void {
            bindGameContent();
            if (!paramsSet) {
                setParams();
            }
            if (this.parent == stageRef) {
                stageRef.removeChild(this);
            }
            stageRef.addChild(DisplayObject(game));
            stageRef.scaleMode = StageScaleMode.SHOW_ALL;
            stageRef.align = "";
            game.addEventListener(Event.ENTER_FRAME, onFrame);
            callHost("loaded", []);
        }

        private function onFrame(event:Event):void {
            stateFrameCounter++;
            if (stateFrameCounter >= 12) {
                stateFrameCounter = 0;
                pushPlayerStateIfChanged();
                pushFavorites();
                syncHidePlayersFromGame();
                captureLoginCredentials();
            }
            if (game == null || game.world == null) {
                return;
            }
            if (optWalkSpeedEnabled && int(game.world.WALKSPEED) != optWalkSpeed) {
                game.world.WALKSPEED = optWalkSpeed;
            }
            optFrameCounter++;
            if (optFrameCounter >= 3) {
                optFrameCounter = 0;
                if (optSkipCutscenes) {
                    Settings.SetSkipCutscenes();
                }
                if (optEnemyMagnet) {
                    Settings.SetEnemyMagnet();
                }
                if (optDisableAnimations) {
                    Settings.DisableAnimationsFrame();
                }
            }
        }

        // Also called immediately on a star change. Never wait for a packet
        // or a player stat to change before invalidating an old flag.
        private function pushFavorites():void {
            var flags:String = Inventory.Favorites(pushFavorites);
            if (flags != lastFavorites) {
                lastFavorites = flags;
                callHost("inventoryFavorites", [flags]);
            }
        }

        private function pushPlayerStateIfChanged():void {
            var state:Object = StateReader.readPlayerState(game);
            if (StateReader.samePlayerState(lastPlayerState, state)) {
                return;
            }
            lastPlayerState = state;
            callHost("playerState", [JSON.stringify(state)]);
        }

        private function captureLoginCredentials():void {
            try {
                if (game == null || game.mcLogin == null || game.mcLogin.ni == null || game.mcLogin.pi == null) {
                    return;
                }
                var u:String = String(game.mcLogin.ni.text || "");
                var p:String = String(game.mcLogin.pi.text || "");
                if (u.length > 0 && p.length > 0) {
                    Root.Username = u;
                    Root.Password = p;
                }
            }
            catch (e:Error) {
            }
        }

        private function syncHidePlayersFromGame():void {
            try {
                if (game == null || game.litePreference == null || game.litePreference.data == null) {
                    return;
                }
                var cur:Boolean = Boolean(game.litePreference.data.bHidePlayers);
                if (!hasReportedHidePlayers || cur != lastReportedHidePlayers) {
                    hasReportedHidePlayers = true;
                    lastReportedHidePlayers = cur;
                    callHost("hidePlayersChanged", [cur ? "true" : "false"]);
                }
            }
            catch (e:Error) {
            }
        }

        // ---- Stateful Host Callbacks ----

        public function login(user:String, pass:String):Boolean {
            try {
                Root.Username = user;
                Root.Password = pass;
                if (game != null && game.login is Function) {
                    game.login(user, pass);
                    return true;
                }
            }
            catch (e:Error) {
            }
            return false;
        }

        public function clickServer(name:String):Boolean {
            try {
                if (game != null && game.mcLogin != null && game.mcLogin.sl != null && game.mcLogin.sl.iList != null) {
                    var list:DisplayObjectContainer = game.mcLogin.sl.iList;
                    var wanted:String = String(name).toLowerCase();
                    for (var i:int = 0; i < list.numChildren; i++) {
                        var entry:* = list.getChildAt(i);
                        try {
                            if (String(entry.tName.ti.text).toLowerCase().indexOf(wanted) >= 0) {
                                DisplayObject(entry).dispatchEvent(new MouseEvent(MouseEvent.CLICK));
                                return true;
                            }
                        }
                        catch (err:Error) {
                        }
                    }
                }
            }
            catch (e:Error) {
            }
            return false;
        }

        public function username():String {
            try {
                return String(game.world.myAvatar.objData.strUsername || "");
            }
            catch (e:Error) {
            }
            return "";
        }

        public function getPlayerState():String {
            return JSON.stringify(StateReader.readPlayerState(game));
        }

        public function getCombatState(withParty:* = false):String {
            return JSON.stringify(StateReader.readCombatState(game, Externalizer.toBool(withParty)));
        }

        public function getCooldowns():String {
            return JSON.stringify(StateReader.readCooldowns(game));
        }

        public function setEnemyMagnet(on:* = true):Boolean {
            optEnemyMagnet = Externalizer.toBool(on);
            return true;
        }

        public function setHidePlayers(on:* = true):Boolean {
            var enabled:Boolean = Externalizer.toBool(on);
            hasReportedHidePlayers = true;
            lastReportedHidePlayers = enabled;
            Settings.SetHidePlayers(enabled, true);
            return true;
        }

        public function setDisableAnimations(on:* = true):Boolean {
            optDisableAnimations = Externalizer.toBool(on);
            Settings.SetDisableAnimations(optDisableAnimations);
            return true;
        }

        public function setSkipCutscenes(on:* = true):Boolean {
            optSkipCutscenes = Externalizer.toBool(on);
            return true;
        }

        public function setWalkSpeed(speed:* = 8):Boolean {
            var parsed:int = int(speed);
            if (parsed > 0) {
                optWalkSpeed = parsed;
            }
            Player.SetWalkSpeed(String(speed));
            return true;
        }

        public function setWalkSpeedOpt(enabled:* = false, speed:* = 8):Boolean {
            optWalkSpeedEnabled = Externalizer.toBool(enabled);
            var parsed:int = int(speed);
            optWalkSpeed = parsed > 0 ? parsed : 8;
            Player.SetWalkSpeed(String(optWalkSpeedEnabled ? optWalkSpeed : 8));
            return true;
        }
    }
}
