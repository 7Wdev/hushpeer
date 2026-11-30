# Bundled styled-text fonts: provenance

These fonts are built by `build.py` (fontTools 4.69.1) from the Google Fonts repository
(`https://github.com/google/fonts`, branch `main`, fetched 2026-11-30). Every source is licensed
under the SIL Open Font License 1.1; the licence of each is in `licenses/`. The outputs are
Modified Versions under the OFL: one static instance, subset to the scripts listed, renamed to a
"Hushpeer ..." family (four sources declare Reserved Font Names, which modified copies may not
use), and marked Regular/upright. They are distributed with the app, never sold on their own.

To rebuild: download the source files below into one directory, check their SHA-256, and run
`python3 -I build.py <directory>`. The build is reproducible (same inputs, same bytes) and
prints each font's letter heights, which are copied into `BUNDLED_FX_FONTS` in
`crates/hushpeer-ui/src/lib.rs`.

| Output | Family | Source (`ofl/<dir>/<file>`) | Instance | Scripts | Reserved Font Name | Source SHA-256 |
|---|---|---|---|---|---|---|
| `HushpeerPosterItalic.ttf` | Hushpeer Poster Italic | `rubik/Rubik-Italic[wght].ttf` | {wght: 900} | Latin, Cyrillic, Hebrew | none | `08c6c4018a5ada8b…` |
| `HushpeerPosterArabic.ttf` | Hushpeer Poster Arabic | `kufam/Kufam-Italic[wght].ttf` | {wght: 900} | Latin, Arabic | none | `37c5cf29cb515099…` |
| `HushpeerRound.ttf` | Hushpeer Round | `rubik/Rubik[wght].ttf` | {wght: 900} | Latin, Cyrillic, Hebrew | none | `1b3a7437ba2af80e…` |
| `HushpeerBubble.ttf` | Hushpeer Bubble | `fredoka/Fredoka[wdth,wght].ttf` | {wght: 700, wdth: 100} | Latin, Hebrew | none | `2ba02e68b152868a…` |
| `HushpeerBubbleArabic.ttf` | Hushpeer Bubble Arabic | `baloobhaijaan2/BalooBhaijaan2[wght].ttf` | {wght: 800} | Latin, Arabic | none | `3e9f07fbc796c0dd…` |
| `HushpeerBrush.ttf` | Hushpeer Brush | `pacifico/Pacifico-Regular.ttf` | static source | Latin, Cyrillic | none | `5b6c0d5334a7bf77…` |
| `HushpeerBrushHebrew.ttf` | Hushpeer Brush Hebrew | `playpensanshebrew/PlaypenSansHebrew[wght].ttf` | {wght: 800} | Latin, Hebrew | none | `0ec8a95033c5a01e…` |
| `HushpeerBrushArabic.ttf` | Hushpeer Brush Arabic | `arefruqaa/ArefRuqaa-Bold.ttf` | static source | Latin, Arabic | EURM10 | `247071015b7eefd6…` |
| `HushpeerSerif.ttf` | Hushpeer Serif | `playfairdisplay/PlayfairDisplay[wght].ttf` | {wght: 700} | Latin, Cyrillic | Playfair Display | `c40f2293766a503b…` |
| `HushpeerSerifHebrew.ttf` | Hushpeer Serif Hebrew | `frankruhllibre/FrankRuhlLibre[wght].ttf` | {wght: 700} | Latin, Hebrew | none | `f9bf26966681037a…` |
| `HushpeerSerifArabic.ttf` | Hushpeer Serif Arabic | `amiri/Amiri-Bold.ttf` | static source | Latin, Arabic | none | `cfccb794268e7d57…` |
| `HushpeerRetro.ttf` | Hushpeer Retro | `anton/Anton-Regular.ttf` | static source | Latin | none | `a4ba3a92350ebb03…` |
| `HushpeerRetroHebrew.ttf` | Hushpeer Retro Hebrew | `karantina/Karantina-Bold.ttf` | static source | Latin, Hebrew | none | `fc099ee72a843fb5…` |
| `HushpeerRetroArabic.ttf` | Hushpeer Retro Arabic | `lalezar/Lalezar-Regular.ttf` | static source | Latin, Arabic | none | `7b80807bc831f141…` |
| `HushpeerPixel.ttf` | Hushpeer Pixel | `handjet/Handjet[ELGR,ELSH,wght].ttf` | {wght: 900, ELGR: 1, ELSH: 2} | Latin, Cyrillic, Greek, Armenian, Hebrew, Arabic | none | `9262749e8bb0b73e…` |
| `HushpeerMono.ttf` | Hushpeer Mono | `ibmplexmono/IBMPlexMono-Bold.ttf` | static source | Latin, Cyrillic | Plex | `ac27abd6450a64dd…` |
| `HushpeerMonoHebrew.ttf` | Hushpeer Mono Hebrew | `ibmplexsanshebrew/IBMPlexSansHebrew-Bold.ttf` | static source | Latin, Hebrew | Plex | `4468a526f606ac74…` |
| `HushpeerMonoArabic.ttf` | Hushpeer Mono Arabic | `ibmplexsansarabic/IBMPlexSansArabic-Bold.ttf` | static source | Latin, Arabic | Plex | `691e0c891a38637a…` |
| `HushpeerMarksHebrew.ttf` | Hushpeer Marks Hebrew | `notosanshebrew/NotoSansHebrew[wdth,wght].ttf` | {wght: 400, wdth: 100} | Hebrew | none | `7ef36a2c3593758c…` |
| `HushpeerMarksHebrewBold.ttf` | Hushpeer Marks Hebrew Bold | `notosanshebrew/NotoSansHebrew[wdth,wght].ttf` | {wght: 800, wdth: 100} | Hebrew | none | `7ef36a2c3593758c…` |
| `HushpeerMarksArabic.ttf` | Hushpeer Marks Arabic | `amiri/Amiri-Regular.ttf` | static source | Arabic | none | `ab391c4147d054c4…` |

Full source hashes:

```
cfccb794268e7d573d857e6d6a67f89cf8a053e8ffd85dfa0c8ec1bb36fc4827  Amiri-Bold.ttf
ab391c4147d054c48976e98322ad0eefe1427aa0e0502a12a4c75d80a70cfcd7  Amiri-Regular.ttf
a4ba3a92350ebb031da0cb47630ac49eb265082ca1bc0450442f4a83ab947cab  Anton-Regular.ttf
247071015b7eefd63f94d6e47949c5d10294ed31bd432f809ba9a219d93f91bb  ArefRuqaa-Bold.ttf
3e9f07fbc796c0ddcb3e6e0aa26f9c86741d9f5b7f5cb72f4ed3c06e55a19336  BalooBhaijaan2[wght].ttf
f9bf26966681037aae894b031bd0dcf2c1bfdfa128dd0640cf276fe62a338a43  FrankRuhlLibre[wght].ttf
2ba02e68b152868aef9ba28e24b3648c7d457fe6f25c761f2c2c53fb61a73fc8  Fredoka[wdth,wght].ttf
9262749e8bb0b73ebcae0e20428689c3c59576eebeb6c4e1020300d2d41bdf4d  Handjet[ELGR,ELSH,wght].ttf
ac27abd6450a64dd94467580a02fe6235156d5b92f2926ebbc8e7489df64e0be  IBMPlexMono-Bold.ttf
691e0c891a38637ae6bbdb69700f8042cb0724a137bee615068ffdb92244f61f  IBMPlexSansArabic-Bold.ttf
4468a526f606ac74e8db9125b785a932cf55a265f8e358855371bed6126a1637  IBMPlexSansHebrew-Bold.ttf
fc099ee72a843fb5b4d574abd099e047eec4cf476a1a2c65fe520e1cdcc897be  Karantina-Bold.ttf
37c5cf29cb515099783461051cf2c927fc18605b3e7e0088f9bd2150aed756a9  Kufam-Italic[wght].ttf
7b80807bc831f141de0f7dcf6816412bf0c548968d548c5156ca388733390ea9  Lalezar-Regular.ttf
7ef36a2c3593758cdb622e1bdef4f84523e92fbc3ccc667438dd80ff54c2de88  NotoSansHebrew[wdth,wght].ttf
5b6c0d5334a7bf77dea52b975c5a0c408878c0f7115ed5b6fb151f634b7bf701  Pacifico-Regular.ttf
c40f2293766a503bc70cce9e512ef844a4ccb7cbcde792fe2ea31d191917d8d6  PlayfairDisplay[wght].ttf
0ec8a95033c5a01e1799c60b49ab76d9922a68f715a081fc1f5587e4d2bb5b69  PlaypenSansHebrew[wght].ttf
08c6c4018a5ada8b517407b46897e46cf6ebb106853fbd3e89addb51d3b59c62  Rubik-Italic[wght].ttf
1b3a7437ba2af80e465e773ed60c5036d1ba6ace492d89046dbcf18fb31e4e88  Rubik[wght].ttf
```

Not built here: `../Barlow-BlackItalic.ttf`, `../BricolageGrotesque-ExtraBold.ttf` and
`../HushpeerFlags.ttf` predate this directory.
