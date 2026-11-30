# Bundled styled-text fonts: provenance

These fonts are built by `build.py` (fontTools 4.69.1) from the Google Fonts repository
(`https://github.com/google/fonts`, branch `main`, fetched 2026-11-30; second set the same day). Every source is licensed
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
| `HushpeerRetroArabic.ttf` | Hushpeer Retro Arabic | `changa/Changa[wght].ttf` | {wght: 800} | Latin, Arabic | none | `7c4f7a14d4b70ac8…` |
| `HushpeerRetroCyrillic.ttf` | Hushpeer Retro Cyrillic | `oswald/Oswald[wght].ttf` | {wght: 700} | Latin (core), Cyrillic | none | `5b38c246e255a12f…` |
| `HushpeerPixel.ttf` | Hushpeer Pixel | `handjet/Handjet[ELGR,ELSH,wght].ttf` | {wght: 900, ELGR: 1, ELSH: 2} | Latin, Cyrillic, Greek, Armenian, Hebrew, Arabic | none | `9262749e8bb0b73e…` |
| `HushpeerMono.ttf` | Hushpeer Mono | `ibmplexmono/IBMPlexMono-Bold.ttf` | static source | Latin, Cyrillic | Plex | `ac27abd6450a64dd…` |
| `HushpeerMonoHebrew.ttf` | Hushpeer Mono Hebrew | `ibmplexsanshebrew/IBMPlexSansHebrew-Bold.ttf` | static source | Latin, Hebrew | Plex | `4468a526f606ac74…` |
| `HushpeerMonoArabic.ttf` | Hushpeer Mono Arabic | `ibmplexsansarabic/IBMPlexSansArabic-Bold.ttf` | static source | Latin, Arabic | Plex | `691e0c891a38637a…` |
| `HushpeerPosterGreek.ttf` | Hushpeer Poster Greek | `firasans/FiraSans-BlackItalic.ttf` | static source | Latin (core), Greek | none | `81bc0f5fac5b1ba5…` |
| `HushpeerBubbleRound.ttf` | Hushpeer Bubble Round | `mplusrounded1c/MPLUSRounded1c-ExtraBold.ttf` | static source | Latin (core), Cyrillic, Greek | none | `990f04475a93ef0c…` |
| `HushpeerBrushGreek.ttf` | Hushpeer Brush Greek | `playpensans/PlaypenSans[wght].ttf` | {wght: 800} | Latin (core), Greek | none | `e083f9da8be210e0…` |
| `HushpeerSerifGreek.ttf` | Hushpeer Serif Greek | `notoserifdisplay/NotoSerifDisplay[wdth,wght].ttf` | {wght: 700, wdth: 100} | Latin (core), Greek | none | `4b661adcf6a5d38b…` |
| `HushpeerRetroGreek.ttf` | Hushpeer Retro Greek | `firasansextracondensed/FiraSansExtraCondensed-Black.ttf` | static source | Latin (core), Greek | none | `9792878489db97d0…` |
| `HushpeerMonoGreek.ttf` | Hushpeer Mono Greek | `jetbrainsmono/JetBrainsMono[wght].ttf` | {wght: 800} | Latin (core), Greek | none | `48715a42ec242c21…` |
| `HushpeerPosterDevanagari.ttf` | Hushpeer Poster Devanagari | `notosansdevanagari/NotoSansDevanagari[wdth,wght].ttf` | {wght: 900, wdth: 100} | Latin (core), Devanagari | none | `14ec4af41f274822…` |
| `HushpeerBubbleDevanagari.ttf` | Hushpeer Bubble Devanagari | `baloo2/Baloo2[wght].ttf` | {wght: 800} | Latin (core), Devanagari | none | `d47a6852548059b1…` |
| `HushpeerRetroDevanagari.ttf` | Hushpeer Retro Devanagari | `notosansdevanagari/NotoSansDevanagari[wdth,wght].ttf` | {wght: 900, wdth: 62.5} | Latin (core), Devanagari | none | `14ec4af41f274822…` |
| `HushpeerBrushDevanagari.ttf` | Hushpeer Brush Devanagari | `kalam/Kalam-Bold.ttf` | static source | Latin (core), Devanagari | none | `2f6576601db015d4…` |
| `HushpeerSerifDevanagari.ttf` | Hushpeer Serif Devanagari | `notoserifdevanagari/NotoSerifDevanagari[wdth,wght].ttf` | {wght: 700, wdth: 100} | Latin (core), Devanagari | none | `1191e07bfeb062d8…` |
| `HushpeerMonoDevanagari.ttf` | Hushpeer Mono Devanagari | `ibmplexsansdevanagari/IBMPlexSansDevanagari-Bold.ttf` | static source | Latin (core), Devanagari | Plex | `8c1a55530a59f4d3…` |
| `HushpeerPosterBengali.ttf` | Hushpeer Poster Bengali | `notosansbengali/NotoSansBengali[wdth,wght].ttf` | {wght: 900, wdth: 100} | Latin (core), Bengali | none | `dcd42978094e584a…` |
| `HushpeerBubbleBengali.ttf` | Hushpeer Bubble Bengali | `balooda2/BalooDa2[wght].ttf` | {wght: 800} | Latin (core), Bengali | none | `8b62a8c4dbe659be…` |
| `HushpeerRetroBengali.ttf` | Hushpeer Retro Bengali | `notosansbengali/NotoSansBengali[wdth,wght].ttf` | {wght: 900, wdth: 62.5} | Latin (core), Bengali | none | `dcd42978094e584a…` |
| `HushpeerBrushBengali.ttf` | Hushpeer Brush Bengali | `galada/Galada-Regular.ttf` | static source | Latin (core), Bengali | Lobster | `acc22b41ee470dc5…` |
| `HushpeerSerifBengali.ttf` | Hushpeer Serif Bengali | `notoserifbengali/NotoSerifBengali[wdth,wght].ttf` | {wght: 700, wdth: 100} | Latin (core), Bengali | none | `083180a7b47cf3b1…` |
| `HushpeerMonoBengali.ttf` | Hushpeer Mono Bengali | `notosansbengali/NotoSansBengali[wdth,wght].ttf` | {wght: 700, wdth: 100} | Latin (core), Bengali | none | `dcd42978094e584a…` |
| `HushpeerPosterTamil.ttf` | Hushpeer Poster Tamil | `notosanstamil/NotoSansTamil[wdth,wght].ttf` | {wght: 900, wdth: 100} | Latin (core), Tamil | none | `aa3a9b321f4b0bb2…` |
| `HushpeerBubbleTamil.ttf` | Hushpeer Bubble Tamil | `baloothambi2/BalooThambi2[wght].ttf` | {wght: 800} | Latin (core), Tamil | none | `6739a11d3557b742…` |
| `HushpeerRetroTamil.ttf` | Hushpeer Retro Tamil | `notosanstamil/NotoSansTamil[wdth,wght].ttf` | {wght: 900, wdth: 62.5} | Latin (core), Tamil | none | `aa3a9b321f4b0bb2…` |
| `HushpeerBrushTamil.ttf` | Hushpeer Brush Tamil | `kavivanar/Kavivanar-Regular.ttf` | static source | Latin (core), Tamil | none | `ab373a218ee8464f…` |
| `HushpeerSerifTamil.ttf` | Hushpeer Serif Tamil | `notoseriftamil/NotoSerifTamil[wdth,wght].ttf` | {wght: 700, wdth: 100} | Latin (core), Tamil | none | `4b10fe56ee22907a…` |
| `HushpeerMonoTamil.ttf` | Hushpeer Mono Tamil | `notosanstamil/NotoSansTamil[wdth,wght].ttf` | {wght: 700, wdth: 100} | Latin (core), Tamil | none | `aa3a9b321f4b0bb2…` |
| `HushpeerPosterThai.ttf` | Hushpeer Poster Thai | `kanit/Kanit-BlackItalic.ttf` | static source | Latin (core), Thai | none | `7fe3f1d87e33e165…` |
| `HushpeerBubbleThai.ttf` | Hushpeer Bubble Thai | `mali/Mali-Bold.ttf` | static source | Latin (core), Thai | none | `3e2f421036c3f91e…` |
| `HushpeerRetroThai.ttf` | Hushpeer Retro Thai | `notosansthai/NotoSansThai[wdth,wght].ttf` | {wght: 900, wdth: 62.5} | Latin (core), Thai | none | `5a1c559bb539583c…` |
| `HushpeerBrushThai.ttf` | Hushpeer Brush Thai | `sriracha/Sriracha-Regular.ttf` | static source | Latin (core), Thai | none | `c3128c30cb21e872…` |
| `HushpeerSerifThai.ttf` | Hushpeer Serif Thai | `notoserifthai/NotoSerifThai[wdth,wght].ttf` | {wght: 700, wdth: 100} | Latin (core), Thai | none | `34a7ad11647c8453…` |
| `HushpeerMonoThai.ttf` | Hushpeer Mono Thai | `ibmplexsansthai/IBMPlexSansThai-Bold.ttf` | static source | Latin (core), Thai | Plex | `f88fbe0a3717c93d…` |
| `HushpeerPosterGeorgian.ttf` | Hushpeer Poster Georgian | `notosansgeorgian/NotoSansGeorgian[wdth,wght].ttf` | {wght: 900, wdth: 100} | Latin (core), Georgian | none | `dc591156f36842d3…` |
| `HushpeerPosterArmenian.ttf` | Hushpeer Poster Armenian | `notosansarmenian/NotoSansArmenian[wdth,wght].ttf` | {wght: 900, wdth: 100} | Latin (core), Armenian | none | `0870908d8318435a…` |
| `HushpeerRetroGeorgian.ttf` | Hushpeer Retro Georgian | `notosansgeorgian/NotoSansGeorgian[wdth,wght].ttf` | {wght: 900, wdth: 62.5} | Latin (core), Georgian | none | `dc591156f36842d3…` |
| `HushpeerRetroArmenian.ttf` | Hushpeer Retro Armenian | `notosansarmenian/NotoSansArmenian[wdth,wght].ttf` | {wght: 900, wdth: 62.5} | Latin (core), Armenian | none | `0870908d8318435a…` |
| `HushpeerPosterEthiopic.ttf` | Hushpeer Poster Ethiopic | `notosansethiopic/NotoSansEthiopic[wdth,wght].ttf` | {wght: 900, wdth: 100} | Latin (core), Ethiopic | none | `0dbccc00b22d180e…` |
| `HushpeerMarksHebrew.ttf` | Hushpeer Marks Hebrew | `notosanshebrew/NotoSansHebrew[wdth,wght].ttf` | {wght: 400, wdth: 100} | Hebrew | none | `7ef36a2c3593758c…` |
| `HushpeerMarksHebrewBold.ttf` | Hushpeer Marks Hebrew Bold | `notosanshebrew/NotoSansHebrew[wdth,wght].ttf` | {wght: 800, wdth: 100} | Hebrew | none | `7ef36a2c3593758c…` |
| `HushpeerMarksArabic.ttf` | Hushpeer Marks Arabic | `amiri/Amiri-Regular.ttf` | static source | Arabic | none | `ab391c4147d054c4…` |

Full source hashes:

```
cfccb794268e7d573d857e6d6a67f89cf8a053e8ffd85dfa0c8ec1bb36fc4827  Amiri-Bold.ttf
ab391c4147d054c48976e98322ad0eefe1427aa0e0502a12a4c75d80a70cfcd7  Amiri-Regular.ttf
a4ba3a92350ebb031da0cb47630ac49eb265082ca1bc0450442f4a83ab947cab  Anton-Regular.ttf
247071015b7eefd63f94d6e47949c5d10294ed31bd432f809ba9a219d93f91bb  ArefRuqaa-Bold.ttf
d47a6852548059b1db49a1319d06d499d546c3fa2237cf9eee9c43c8abb025c2  Baloo2[wght].ttf
3e9f07fbc796c0ddcb3e6e0aa26f9c86741d9f5b7f5cb72f4ed3c06e55a19336  BalooBhaijaan2[wght].ttf
8b62a8c4dbe659be5e4d40c19b7b3012120335b333205c5aa101b45cdb449cff  BalooDa2[wght].ttf
6739a11d3557b7426f0f43ce3a22ff6fbfee2d3be56ffb4df093d35d3460bf73  BalooThambi2[wght].ttf
7c4f7a14d4b70ac8816ea8df3a0b127aee4c5f5af7239aca2afecc84ddc7f4d3  Changa[wght].ttf
81bc0f5fac5b1ba562c1625319676e8202fec01b47e1e09b35db88210c30cf68  FiraSans-BlackItalic.ttf
9792878489db97d068aaf115cab50bdadd1e843274ff51b3786ca8102ba16a87  FiraSansExtraCondensed-Black.ttf
f9bf26966681037aae894b031bd0dcf2c1bfdfa128dd0640cf276fe62a338a43  FrankRuhlLibre[wght].ttf
2ba02e68b152868aef9ba28e24b3648c7d457fe6f25c761f2c2c53fb61a73fc8  Fredoka[wdth,wght].ttf
acc22b41ee470dc542e15b5f8907c7fbebef1b9c01eb20e4127bdbf052b006ee  Galada-Regular.ttf
9262749e8bb0b73ebcae0e20428689c3c59576eebeb6c4e1020300d2d41bdf4d  Handjet[ELGR,ELSH,wght].ttf
ac27abd6450a64dd94467580a02fe6235156d5b92f2926ebbc8e7489df64e0be  IBMPlexMono-Bold.ttf
691e0c891a38637ae6bbdb69700f8042cb0724a137bee615068ffdb92244f61f  IBMPlexSansArabic-Bold.ttf
8c1a55530a59f4d3df71e36ed7090e78511cf1e03c32b932c693ae6ac603b38f  IBMPlexSansDevanagari-Bold.ttf
4468a526f606ac74e8db9125b785a932cf55a265f8e358855371bed6126a1637  IBMPlexSansHebrew-Bold.ttf
f88fbe0a3717c93deddf4b13e50a05c9adcd38f58d675d9d5d0b869961851667  IBMPlexSansThai-Bold.ttf
48715a42ec242c21e9f02692891e147d022299a52e48d5e413e1a942193ffeda  JetBrainsMono[wght].ttf
2f6576601db015d4f6c08678120277fc8510b98c06e932ce7a6a9cbff4cbdded  Kalam-Bold.ttf
7fe3f1d87e33e165eae2d664e42a31faf542d24e431a2e7da36f4e4eee5f8529  Kanit-BlackItalic.ttf
fc099ee72a843fb5b4d574abd099e047eec4cf476a1a2c65fe520e1cdcc897be  Karantina-Bold.ttf
ab373a218ee8464fee6ed14ee864d5a6c5146ca0458f0a61678a1889fe44b710  Kavivanar-Regular.ttf
37c5cf29cb515099783461051cf2c927fc18605b3e7e0088f9bd2150aed756a9  Kufam-Italic[wght].ttf
990f04475a93ef0c7a3fadbaa3307d449172c75ca7c0f9bd754c614b93190e15  MPLUSRounded1c-ExtraBold.ttf
3e2f421036c3f91eb5ef34650a5cd2116c737a542147769437a9856a455d4462  Mali-Bold.ttf
0870908d8318435a5daf1cd280ae15063f990cd9ad60f3e94c734ce9e1ffef71  NotoSansArmenian[wdth,wght].ttf
dcd42978094e584a849c84a51450eeac40c8826057d566ea6d4b9627a403a05a  NotoSansBengali[wdth,wght].ttf
14ec4af41f27482216d1c2229f417ff9b1425e1babb014e57d1d40d03229853e  NotoSansDevanagari[wdth,wght].ttf
0dbccc00b22d180ebd6a4bd8a733918a29e709fa6798023adc3e6cd40da65077  NotoSansEthiopic[wdth,wght].ttf
dc591156f36842d38996c4a7a17fee9bb58e45da3e2cac7a31b7d33de700adb9  NotoSansGeorgian[wdth,wght].ttf
7ef36a2c3593758cdb622e1bdef4f84523e92fbc3ccc667438dd80ff54c2de88  NotoSansHebrew[wdth,wght].ttf
aa3a9b321f4b0bb2c40203ffbde9af89713227866e0e13f76e5b9eeea727cf88  NotoSansTamil[wdth,wght].ttf
5a1c559bb539583c8a1fd99d1c5b9491e5e14478c9cd2bd0970d5c3096cc9ef8  NotoSansThai[wdth,wght].ttf
083180a7b47cf3b101ed55a8724aa1b38869daa9baf23b7cf198f9d225365aba  NotoSerifBengali[wdth,wght].ttf
1191e07bfeb062d80e252eb85b0eafdfbda1e350707a2a60628668e8f677dbbb  NotoSerifDevanagari[wdth,wght].ttf
4b661adcf6a5d38bf5befdc4d976e8a7238a4aeb57e62c1c1a67775380a09df9  NotoSerifDisplay[wdth,wght].ttf
4b10fe56ee22907a80136c16dbe386ee20f3bf116332b35128bb35eeb775d91e  NotoSerifTamil[wdth,wght].ttf
34a7ad11647c845303aabdde639059806c56b84719e5d2ceb28eb038711bdf53  NotoSerifThai[wdth,wght].ttf
5b38c246e255a12f5712d640d56bcced0472466fc68983d2d0410ec0457c2817  Oswald[wght].ttf
5b6c0d5334a7bf77dea52b975c5a0c408878c0f7115ed5b6fb151f634b7bf701  Pacifico-Regular.ttf
c40f2293766a503bc70cce9e512ef844a4ccb7cbcde792fe2ea31d191917d8d6  PlayfairDisplay[wght].ttf
0ec8a95033c5a01e1799c60b49ab76d9922a68f715a081fc1f5587e4d2bb5b69  PlaypenSansHebrew[wght].ttf
e083f9da8be210e08ea982ab510894641aab37590e70620d6db73f8de881ec4a  PlaypenSans[wght].ttf
08c6c4018a5ada8b517407b46897e46cf6ebb106853fbd3e89addb51d3b59c62  Rubik-Italic[wght].ttf
1b3a7437ba2af80e465e773ed60c5036d1ba6ace492d89046dbcf18fb31e4e88  Rubik[wght].ttf
c3128c30cb21e8724b792586c87059d1b5eceae10d9957ba2ab26c80bbed3669  Sriracha-Regular.ttf
```

Not built here: `../Barlow-BlackItalic.ttf`, `../BricolageGrotesque-ExtraBold.ttf` and
`../HushpeerFlags.ttf` predate this directory.
