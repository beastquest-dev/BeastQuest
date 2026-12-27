# Release bot

Watches the BeastQuest releases on GitHub and posts each new one in the Discord **#releases** channel, with what was added, changed and fixed. It looks every 5 minutes.

- Write the GitHub release notes under the headings `## Added`, `## Changed`, `## Fixed`, `## Removed` and `## Known issues`. The post uses those, plus the first paragraph. Install steps are left out.
- A release goes up only when it is published, is not marked as a pre-release and its DMG is uploaded.
- Edit the notes on GitHub and the post changes too.
- It never pings anyone, and never posts a release twice.

## Set up

1. Copy `config.example.json` to `config.json` and fill it in. Make a `data` folder.
2. Put the bot token in `token`, or set `TOKEN_FILE` in `.env` to the file that already holds it.
3. The bot needs View Channel, Send Messages, Embed Links, Attach Files and Read Message History in the channel.
4. `docker compose up -d --build`

On its first run it notes the releases already out and stays quiet about them. `data/releases.json` holds what was posted.
