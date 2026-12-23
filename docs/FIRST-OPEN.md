# Opening BeastQuest for the first time

BeastQuest is not signed with an Apple developer certificate and is not notarized by Apple. So macOS stops it the first time you open it. You allow it once, for this one app. You do not need to change any Mac-wide setting, and you should not.

## 1. Check the download

Download `BeastQuest-<version>-arm64.dmg` and its `.sha256` file from [Releases](https://github.com/beastquest-dev/BeastQuest/releases). Put both in one folder, open Terminal there, and run:

```bash
shasum -a 256 -c BeastQuest-*-arm64.dmg.sha256
```

You want `OK`. Anything else means the file is not the one that was published. Do not open it.

A checksum from the same page as the download shows the file arrived whole. It cannot show that the page itself was not tampered with.

## 2. Move it to Applications

Open the DMG and drag `BeastQuest` onto `Applications`.

The app keeps the mark macOS puts on downloaded files, so macOS checks it when you open it. That is expected.

## 3. Open it once

Double-click BeastQuest in Applications. macOS refuses to open it.

macOS may show a message saying it can't check the app, or it may refuse with no message at all. Both happen. If a message appears, close it with the button that does not move the app to the Trash. If nothing appears and the app does not start, that is the refusal. Go to step 4 either way.

## 4. Allow it in System Settings

These are Apple's steps, from its support page "Open a Mac app from an unknown developer" (https://support.apple.com/guide/mac-help/mh40616/mac):

1. Choose Apple menu > System Settings, then click Privacy & Security in the sidebar.
2. Scroll down to the Security section. Find the line about BeastQuest being blocked and click Open.
3. Click Open Anyway. Apple says this button is there for about an hour after you tried to open the app, so do this soon after step 3.
4. Enter your login password, then click OK.

Apple says the app is then saved as an exception to your security settings, and you can open it by double-clicking it from then on.

If Privacy & Security shows no line about BeastQuest, do step 3 again (double-click the app in Applications), then come back. Leave the "Allow applications from" setting as it is.

Apple's general page on this is "Safely open apps on your Mac" (https://support.apple.com/en-us/102445). Apple warns there that opening apps this way is the most common way a Mac gets malware. Only do it for a copy whose checksum said OK, downloaded from the Releases page.

## 5. A new version

A new version is a new download. Do step 1 again with the new version's checksum, then replace the old app in Applications with the new one. Your settings, saved accounts and scripts are kept outside the app, so replacing it keeps them.

Because BeastQuest is not signed with a developer certificate, macOS treats each new version as a new app it has not seen. So expect these:

- **Open Anyway again.** The new version may be refused the first time you open it, just like the first one was. Do steps 3 and 4 again. Approving the old version does not carry over.
- **The Documents folder.** The script library lives in `Documents/BeastQuest/Scripts`. macOS may ask again whether BeastQuest can reach files in your Documents folder. Click Allow; if you click Don't Allow, the library can't load until you turn it back on in System Settings > Privacy & Security > Files and Folders > BeastQuest.
- **No Keychain prompts.** BeastQuest keeps nothing in your Keychain, so an update brings no Keychain question from it. If a Keychain prompt names BeastQuest, deny it and report it.
- **Scripts start at once.** Pressing Run starts a script without asking, also after a library update changed it. A run uses the files exactly as they were when you pressed Run. To see what a script does first, open its preview in Farm.

## What not to do

- Do not turn Gatekeeper off, and do not run Terminal commands that strip macOS's download marks from files in general. That would let every app open without a check, not just this one.
- Do not approve a copy whose checksum did not say OK.
- Do not approve an app called BeastQuest that you were not expecting.

[SECURITY.md](SECURITY.md) explains what the app can and cannot reach on your Mac, and how to check it yourself with the audit.
