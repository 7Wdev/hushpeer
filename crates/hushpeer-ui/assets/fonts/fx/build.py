#!/usr/bin/env python3
"""Builds the bundled styled-text fonts in this directory from Google Fonts sources.

Usage (fontTools 4.x):
    python3 -I build.py <directory with the source files listed in SOURCES>

Each output is one static weight, subset to the scripts it serves, renamed to a
"Hushpeer ..." family (four sources have OFL Reserved Font Names, which modified
copies may not use), and marked Regular/upright so no platform synthesises bold
or italic on top of it. The script also prints each output's letter height
(`ink`) used to calibrate sizes in `crates/hushpeer-ui/src/lib.rs`
(`BUNDLED_FX_FONTS`).
"""
import hashlib
import sys
from pathlib import Path

from fontTools.pens.boundsPen import BoundsPen
from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

LATIN = list(range(0x20, 0x250)) + list(range(0x1E00, 0x1F00)) + list(range(0x2000, 0x2070)) \
    + list(range(0x20A0, 0x20C1)) + [0x2122, 0x2190, 0x2192, 0x25CC]
# Latin carried by the faces of other scripts, for words mixed into their text.
LATIN_CORE = list(range(0x20, 0x7F)) + list(range(0xA0, 0x180)) + list(range(0x2000, 0x2070)) \
    + list(range(0x20A0, 0x20C1)) + [0x2122, 0x25CC]
CYRILLIC = list(range(0x400, 0x530))
GREEK = list(range(0x370, 0x400))
ARMENIAN = list(range(0x530, 0x590))
HEBREW = list(range(0x590, 0x600)) + list(range(0xFB1D, 0xFB50))
ARABIC = list(range(0x600, 0x700)) + list(range(0x750, 0x780)) + list(range(0x870, 0x900))
MARKS = list(range(0x300, 0x370)) + list(range(0x200B, 0x2010)) + list(range(0x2066, 0x206A))
DEVANAGARI = list(range(0x900, 0x980)) + list(range(0xA8E0, 0xA900)) + list(range(0x1CD0, 0x1D00))
BENGALI = list(range(0x980, 0xA00)) + [0x964, 0x965]
TAMIL = list(range(0xB80, 0xC00)) + [0x964, 0x965]
THAI = list(range(0xE00, 0xE80))
GEORGIAN = list(range(0x10A0, 0x1100)) + list(range(0x1C90, 0x1CC0)) + list(range(0x2D00, 0x2D30))
ARMENIAN_FULL = ARMENIAN + list(range(0xFB13, 0xFB18))
ETHIOPIC = list(range(0x1200, 0x13A0)) + list(range(0x2D80, 0x2DE0)) + list(range(0xAB00, 0xAB30))

# (output file, family name, source file, variable-axis location, unicode ranges,
#  script whose letter height is measured)
SOURCES = [
    ("HushpeerPosterItalic.ttf", "Hushpeer Poster Italic", "Rubik-Italic[wght].ttf",
     {"wght": 900}, LATIN + CYRILLIC + HEBREW, "hebrew"),
    ("HushpeerPosterArabic.ttf", "Hushpeer Poster Arabic", "Kufam-Italic[wght].ttf",
     {"wght": 900}, LATIN + ARABIC, "arabic"),
    ("HushpeerRound.ttf", "Hushpeer Round", "Rubik[wght].ttf",
     {"wght": 900}, LATIN + CYRILLIC + HEBREW, "hebrew"),
    ("HushpeerBubble.ttf", "Hushpeer Bubble", "Fredoka[wdth,wght].ttf",
     {"wght": 700, "wdth": 100}, LATIN + HEBREW, "hebrew"),
    ("HushpeerBubbleArabic.ttf", "Hushpeer Bubble Arabic", "BalooBhaijaan2[wght].ttf",
     {"wght": 800}, LATIN + ARABIC, "arabic"),
    ("HushpeerBrush.ttf", "Hushpeer Brush", "Pacifico-Regular.ttf",
     {}, LATIN + CYRILLIC, "latin"),
    ("HushpeerBrushHebrew.ttf", "Hushpeer Brush Hebrew", "PlaypenSansHebrew[wght].ttf",
     {"wght": 800}, LATIN + HEBREW, "hebrew"),
    ("HushpeerBrushArabic.ttf", "Hushpeer Brush Arabic", "ArefRuqaa-Bold.ttf",
     {}, LATIN + ARABIC, "arabic"),
    ("HushpeerSerif.ttf", "Hushpeer Serif", "PlayfairDisplay[wght].ttf",
     {"wght": 700}, LATIN + CYRILLIC, "latin"),
    ("HushpeerSerifHebrew.ttf", "Hushpeer Serif Hebrew", "FrankRuhlLibre[wght].ttf",
     {"wght": 700}, LATIN + HEBREW, "hebrew"),
    ("HushpeerSerifArabic.ttf", "Hushpeer Serif Arabic", "Amiri-Bold.ttf",
     {}, LATIN + ARABIC, "arabic"),
    ("HushpeerRetro.ttf", "Hushpeer Retro", "Anton-Regular.ttf",
     {}, LATIN, "latin"),
    ("HushpeerRetroHebrew.ttf", "Hushpeer Retro Hebrew", "Karantina-Bold.ttf",
     {}, LATIN + HEBREW, "hebrew"),
    ("HushpeerRetroArabic.ttf", "Hushpeer Retro Arabic", "Changa[wght].ttf",
     {"wght": 800}, LATIN + ARABIC, "arabic"),
    ("HushpeerRetroCyrillic.ttf", "Hushpeer Retro Cyrillic", "Oswald[wght].ttf",
     {"wght": 700}, LATIN_CORE + CYRILLIC, "latin"),
    ("HushpeerPixel.ttf", "Hushpeer Pixel", "Handjet[ELGR,ELSH,wght].ttf",
     {"wght": 900, "ELGR": 1, "ELSH": 2}, LATIN + CYRILLIC + GREEK + ARMENIAN + HEBREW + ARABIC,
     "latin"),
    ("HushpeerMono.ttf", "Hushpeer Mono", "IBMPlexMono-Bold.ttf",
     {}, LATIN + CYRILLIC, "latin"),
    ("HushpeerMonoHebrew.ttf", "Hushpeer Mono Hebrew", "IBMPlexSansHebrew-Bold.ttf",
     {}, LATIN + HEBREW, "hebrew"),
    ("HushpeerMonoArabic.ttf", "Hushpeer Mono Arabic", "IBMPlexSansArabic-Bold.ttf",
     {}, LATIN + ARABIC, "arabic"),
    # Greek: one face per style, matched to the Latin ones.
    ("HushpeerPosterGreek.ttf", "Hushpeer Poster Greek", "FiraSans-BlackItalic.ttf",
     {}, LATIN_CORE + GREEK, "greek"),
    ("HushpeerBubbleRound.ttf", "Hushpeer Bubble Round", "MPLUSRounded1c-ExtraBold.ttf",
     {}, LATIN_CORE + GREEK + CYRILLIC, "greek"),
    ("HushpeerBrushGreek.ttf", "Hushpeer Brush Greek", "PlaypenSans[wght].ttf",
     {"wght": 800}, LATIN_CORE + GREEK, "greek"),
    ("HushpeerSerifGreek.ttf", "Hushpeer Serif Greek", "NotoSerifDisplay[wdth,wght].ttf",
     {"wght": 700, "wdth": 100}, LATIN_CORE + GREEK, "greek"),
    ("HushpeerRetroGreek.ttf", "Hushpeer Retro Greek", "FiraSansExtraCondensed-Black.ttf",
     {}, LATIN_CORE + GREEK, "greek"),
    ("HushpeerMonoGreek.ttf", "Hushpeer Mono Greek", "JetBrainsMono[wght].ttf",
     {"wght": 800}, LATIN_CORE + GREEK, "greek"),
    # Devanagari, Bengali, Tamil, Thai: Noto (poster, condensed retro, serif), the Baloo family
    # (bubble), a handwriting face (brush) and a plain sans (mono).
    ("HushpeerPosterDevanagari.ttf", "Hushpeer Poster Devanagari", "NotoSansDevanagari[wdth,wght].ttf",
     {"wght": 900, "wdth": 100}, LATIN_CORE + DEVANAGARI, "devanagari"),
    ("HushpeerBubbleDevanagari.ttf", "Hushpeer Bubble Devanagari", "Baloo2[wght].ttf",
     {"wght": 800}, LATIN_CORE + DEVANAGARI, "devanagari"),
    ("HushpeerRetroDevanagari.ttf", "Hushpeer Retro Devanagari", "NotoSansDevanagari[wdth,wght].ttf",
     {"wght": 900, "wdth": 62.5}, LATIN_CORE + DEVANAGARI, "devanagari"),
    ("HushpeerBrushDevanagari.ttf", "Hushpeer Brush Devanagari", "Kalam-Bold.ttf",
     {}, LATIN_CORE + DEVANAGARI, "devanagari"),
    ("HushpeerSerifDevanagari.ttf", "Hushpeer Serif Devanagari", "NotoSerifDevanagari[wdth,wght].ttf",
     {"wght": 700, "wdth": 100}, LATIN_CORE + DEVANAGARI, "devanagari"),
    ("HushpeerMonoDevanagari.ttf", "Hushpeer Mono Devanagari", "IBMPlexSansDevanagari-Bold.ttf",
     {}, LATIN_CORE + DEVANAGARI, "devanagari"),
    ("HushpeerPosterBengali.ttf", "Hushpeer Poster Bengali", "NotoSansBengali[wdth,wght].ttf",
     {"wght": 900, "wdth": 100}, LATIN_CORE + BENGALI, "bengali"),
    ("HushpeerBubbleBengali.ttf", "Hushpeer Bubble Bengali", "BalooDa2[wght].ttf",
     {"wght": 800}, LATIN_CORE + BENGALI, "bengali"),
    ("HushpeerRetroBengali.ttf", "Hushpeer Retro Bengali", "NotoSansBengali[wdth,wght].ttf",
     {"wght": 900, "wdth": 62.5}, LATIN_CORE + BENGALI, "bengali"),
    ("HushpeerBrushBengali.ttf", "Hushpeer Brush Bengali", "Galada-Regular.ttf",
     {}, LATIN_CORE + BENGALI, "bengali"),
    ("HushpeerSerifBengali.ttf", "Hushpeer Serif Bengali", "NotoSerifBengali[wdth,wght].ttf",
     {"wght": 700, "wdth": 100}, LATIN_CORE + BENGALI, "bengali"),
    ("HushpeerMonoBengali.ttf", "Hushpeer Mono Bengali", "NotoSansBengali[wdth,wght].ttf",
     {"wght": 700, "wdth": 100}, LATIN_CORE + BENGALI, "bengali"),
    ("HushpeerPosterTamil.ttf", "Hushpeer Poster Tamil", "NotoSansTamil[wdth,wght].ttf",
     {"wght": 900, "wdth": 100}, LATIN_CORE + TAMIL, "tamil"),
    ("HushpeerBubbleTamil.ttf", "Hushpeer Bubble Tamil", "BalooThambi2[wght].ttf",
     {"wght": 800}, LATIN_CORE + TAMIL, "tamil"),
    ("HushpeerRetroTamil.ttf", "Hushpeer Retro Tamil", "NotoSansTamil[wdth,wght].ttf",
     {"wght": 900, "wdth": 62.5}, LATIN_CORE + TAMIL, "tamil"),
    ("HushpeerBrushTamil.ttf", "Hushpeer Brush Tamil", "Kavivanar-Regular.ttf",
     {}, LATIN_CORE + TAMIL, "tamil"),
    ("HushpeerSerifTamil.ttf", "Hushpeer Serif Tamil", "NotoSerifTamil[wdth,wght].ttf",
     {"wght": 700, "wdth": 100}, LATIN_CORE + TAMIL, "tamil"),
    ("HushpeerMonoTamil.ttf", "Hushpeer Mono Tamil", "NotoSansTamil[wdth,wght].ttf",
     {"wght": 700, "wdth": 100}, LATIN_CORE + TAMIL, "tamil"),
    ("HushpeerPosterThai.ttf", "Hushpeer Poster Thai", "Kanit-BlackItalic.ttf",
     {}, LATIN_CORE + THAI, "thai"),
    ("HushpeerBubbleThai.ttf", "Hushpeer Bubble Thai", "Mali-Bold.ttf",
     {}, LATIN_CORE + THAI, "thai"),
    ("HushpeerRetroThai.ttf", "Hushpeer Retro Thai", "NotoSansThai[wdth,wght].ttf",
     {"wght": 900, "wdth": 62.5}, LATIN_CORE + THAI, "thai"),
    ("HushpeerBrushThai.ttf", "Hushpeer Brush Thai", "Sriracha-Regular.ttf",
     {}, LATIN_CORE + THAI, "thai"),
    ("HushpeerSerifThai.ttf", "Hushpeer Serif Thai", "NotoSerifThai[wdth,wght].ttf",
     {"wght": 700, "wdth": 100}, LATIN_CORE + THAI, "thai"),
    ("HushpeerMonoThai.ttf", "Hushpeer Mono Thai", "IBMPlexSansThai-Bold.ttf",
     {}, LATIN_CORE + THAI, "thai"),
    # Georgian, Armenian, Ethiopic: a black face for every heavy style (condensed for Retro).
    ("HushpeerPosterGeorgian.ttf", "Hushpeer Poster Georgian", "NotoSansGeorgian[wdth,wght].ttf",
     {"wght": 900, "wdth": 100}, LATIN_CORE + GEORGIAN, "georgian"),
    ("HushpeerPosterArmenian.ttf", "Hushpeer Poster Armenian", "NotoSansArmenian[wdth,wght].ttf",
     {"wght": 900, "wdth": 100}, LATIN_CORE + ARMENIAN_FULL, "armenian"),
    ("HushpeerRetroGeorgian.ttf", "Hushpeer Retro Georgian", "NotoSansGeorgian[wdth,wght].ttf",
     {"wght": 900, "wdth": 62.5}, LATIN_CORE + GEORGIAN, "georgian"),
    ("HushpeerRetroArmenian.ttf", "Hushpeer Retro Armenian", "NotoSansArmenian[wdth,wght].ttf",
     {"wght": 900, "wdth": 62.5}, LATIN_CORE + ARMENIAN_FULL, "armenian"),
    ("HushpeerPosterEthiopic.ttf", "Hushpeer Poster Ethiopic", "NotoSansEthiopic[wdth,wght].ttf",
     {"wght": 900, "wdth": 100}, LATIN_CORE + ETHIOPIC, "ethiopic"),
    # Complete diacritics: words with Hebrew cantillation or rare points, or Arabic Quranic
    # marks, are drawn in these (every mark positioned by the same font as its letter).
    ("HushpeerMarksHebrew.ttf", "Hushpeer Marks Hebrew", "NotoSansHebrew[wdth,wght].ttf",
     {"wght": 400, "wdth": 100}, HEBREW, "hebrew"),
    ("HushpeerMarksHebrewBold.ttf", "Hushpeer Marks Hebrew Bold", "NotoSansHebrew[wdth,wght].ttf",
     {"wght": 800, "wdth": 100}, HEBREW, "hebrew"),
    ("HushpeerMarksArabic.ttf", "Hushpeer Marks Arabic", "Amiri-Regular.ttf",
     {}, ARABIC, "arabic"),
]

# Letters whose height stands for the script's visual size: Latin and Cyrillic
# capitals, Hebrew letters without ascender or descender, Arabic alef and lam.
PROBES = {
    "latin": "HEIN",
    "hebrew": "הבםס",
    "arabic": "الكط",
    # Greek and Armenian capitals; the top of the headline of Devanagari and Bengali
    # consonants; the body of Tamil, Thai, Georgian (mkhedruli) and Ethiopic letters.
    "greek": "ΗΕΙΝ",
    "armenian": "ՀՈՍՆ",
    "devanagari": "कमनप",
    "bengali": "কমনপ",
    "tamil": "கமனப",
    "thai": "กมนบ",
    "georgian": "აოვე",
    "ethiopic": "ሀለመሰ",
}


def ink_height(font: TTFont, chars: str) -> float:
    """Median height above the baseline of `chars`, as a fraction of the em."""
    cmap = font.getBestCmap()
    glyphs = font.getGlyphSet()
    heights = []
    for c in chars:
        name = cmap.get(ord(c))
        if name is None:
            continue
        pen = BoundsPen(glyphs)
        glyphs[name].draw(pen)
        if pen.bounds:
            heights.append(pen.bounds[3])
    if not heights:
        return 0.0  # the font has no letters of that script (Latin in a Hebrew-only subset)
    heights.sort()
    return heights[len(heights) // 2] / font["head"].unitsPerEm


def rename(font: TTFont, family: str) -> None:
    ps = family.replace(" ", "") + "-Regular"
    name = font["name"]
    for rec in list(name.names):
        if rec.nameID in (1, 2, 3, 4, 6, 16, 17, 21, 22, 25):
            name.removeNames(nameID=rec.nameID)
    for nid, value in ((1, family), (2, "Regular"), (3, f"Hushpeer:{ps}"), (4, family), (6, ps)):
        name.setName(value, nid, 3, 1, 0x409)
        name.setName(value, nid, 1, 0, 0)
    os2 = font["OS/2"]
    os2.usWeightClass = 400
    os2.fsSelection = (os2.fsSelection & ~0b1100001) | 0b1000000  # REGULAR, not ITALIC/BOLD
    font["head"].macStyle = 0
    if "STAT" in font:
        del font["STAT"]


def main() -> None:
    src = Path(sys.argv[1])
    out = Path(__file__).resolve().parent
    for file, family, source, location, unicodes, probe in SOURCES:
        path = src / source
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        font = TTFont(path)
        if location:
            font = instantiateVariableFont(font, location, updateFontNames=False)
        options = Options()
        # Shaping and default display features only (joining, conjuncts, marks, kerning,
        # contextual alternates); stylistic sets and alternates are never applied by the app.
        options.name_IDs = ["*"]
        options.name_languages = ["*"]
        options.notdef_outline = True
        options.glyph_names = False
        options.hinting = False
        subsetter = Subsetter(options)
        subsetter.populate(unicodes=unicodes + MARKS)
        subsetter.subset(font)
        rename(font, family)
        font.recalcTimestamp = False  # reproducible output
        font.save(out / file)
        size = (out / file).stat().st_size
        print(f"{file:28s} {size:7d} B  ink={ink_height(font, PROBES[probe]):.4f}  "
              f"latin_ink={ink_height(font, PROBES['latin']):.4f}  src={source} sha256={digest}")


if __name__ == "__main__":
    main()
