# Open sound index

`index.json` is the curated list of free sounds and music that CutForge shows next to
its built-in Starter Pack, your own folders and Freesound. The app downloads the latest
version of this file from the `main` branch, so merging a change here updates every
install without a new release.

## Rules

- **Only `CC0` or `CC-BY` licenses.** Anything NonCommercial, NoDerivatives,
  ShareAlike-only, "royalty free with registration" or unclear is not accepted. The app
  drops any other license value.
- **Direct `https://` links to a single audio file** (wav, mp3, ogg, flac, m4a...), hosted
  by the original publisher or an archive that allows hot-linking. No zip packs.
- **Check every entry yourself** on the source page before adding it, and put that page in
  `sourceUrl`. Never add Mojang/Minecraft game assets.

## Entry format

```json
{
  "id": "unique-stable-id",
  "title": "Wooden Door Creak",
  "category": "SFX",
  "tags": ["Foley"],
  "license": "CC0",
  "author": "Name of the creator",
  "url": "https://example.org/files/door_creak.wav",
  "sourceUrl": "https://example.org/sounds/door-creak",
  "duration": 1.8,
  "credit": "Optional: exact credit line for CC-BY sounds"
}
```

`category` is one of `Minecraft / Gaming`, `SFX`, `Music`, `Transitions`, `UI & Clicks`,
`Ambience`. `tags` may use `Whoosh`, `Impact`, `Pop`, `Chill`, `Tension`, `Retro`,
`Sub Bass`, `Foley`. For `CC-BY` entries without a `credit`, the app builds one from the
title, author and source page.
