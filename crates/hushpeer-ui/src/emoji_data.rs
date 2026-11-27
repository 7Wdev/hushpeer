//! Rich searchable Emoji Studio catalog (8 categories, 250+ emojis with names,
//! keywords, Material Symbol category icons, and Unicode skin-tone modifier support).

use gpui_kit_material::icons::Symbol;

#[derive(Clone, Copy, Debug)]
pub struct EmojiEntry {
    pub glyph: &'static str,
    pub name: &'static str,
    pub keywords: &'static str,
    pub supports_tone: bool,
}

pub struct EmojiCategory {
    pub id: &'static str,
    pub symbol: Symbol,
    pub label: &'static str,
    pub emojis: &'static [EmojiEntry],
}

pub struct SkinToneOption {
    pub label: &'static str,
    pub modifier: &'static str,
    pub swatch_hex: u32,
}

pub const SKIN_TONES: [SkinToneOption; 6] = [
    SkinToneOption {
        label: "Default",
        modifier: "",
        swatch_hex: 0xF7C948,
    },
    SkinToneOption {
        label: "Light",
        modifier: "\u{1F3FB}",
        swatch_hex: 0xF6D7C3,
    },
    SkinToneOption {
        label: "Medium-Light",
        modifier: "\u{1F3FC}",
        swatch_hex: 0xE0B187,
    },
    SkinToneOption {
        label: "Medium",
        modifier: "\u{1F3FD}",
        swatch_hex: 0xB9855A,
    },
    SkinToneOption {
        label: "Medium-Dark",
        modifier: "\u{1F3FE}",
        swatch_hex: 0x8C5A3C,
    },
    SkinToneOption {
        label: "Dark",
        modifier: "\u{1F3FF}",
        swatch_hex: 0x54382A,
    },
];

pub fn apply_skin_tone(glyph: &str, supports_tone: bool, tone_idx: usize) -> String {
    if !supports_tone || tone_idx == 0 || tone_idx >= SKIN_TONES.len() {
        return glyph.to_string();
    }
    let trimmed = glyph.trim_end_matches('\u{FE0F}');
    format!("{trimmed}{}", SKIN_TONES[tone_idx].modifier)
}

pub fn search_emojis(query: &str) -> Vec<&'static EmojiEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen: Vec<&'static str> = Vec::new();
    for cat in &EMOJI_CATEGORIES {
        for e in cat.emojis {
            if seen.contains(&e.glyph) {
                continue;
            }
            if e.name.to_lowercase().contains(&q)
                || e.keywords.to_lowercase().contains(&q)
                || e.glyph == q
            {
                seen.push(e.glyph);
                out.push(e);
            }
        }
    }
    out
}

pub fn lookup_emoji_name(glyph: &str) -> &'static str {
    let base = glyph.trim_end_matches(['\u{1F3FB}', '\u{1F3FC}', '\u{1F3FD}', '\u{1F3FE}', '\u{1F3FF}', '\u{FE0F}']);
    for cat in &EMOJI_CATEGORIES {
        for e in cat.emojis {
            if e.glyph == glyph || e.glyph.trim_end_matches('\u{FE0F}') == base {
                return e.name;
            }
        }
    }
    "Emoji"
}

const fn e(glyph: &'static str, name: &'static str, keywords: &'static str) -> EmojiEntry {
    EmojiEntry {
        glyph,
        name,
        keywords,
        supports_tone: false,
    }
}

const fn et(glyph: &'static str, name: &'static str, keywords: &'static str) -> EmojiEntry {
    EmojiEntry {
        glyph,
        name,
        keywords,
        supports_tone: true,
    }
}

pub const EMOJI_CATEGORIES: [EmojiCategory; 8] = [
    EmojiCategory {
        id: "popular",
        symbol: Symbol::SCHEDULE,
        label: "Popular & Recent",
        emojis: &[
            e("❤️", "Red Heart", "love like favorite"),
            e("🔥", "Fire", "lit hot flame hype"),
            et("🙌", "Raising Hands", "hooray celebrate praise"),
            e("😂", "Face with Tears of Joy", "laugh lol funny haha"),
            e("😍", "Smiling Face with Heart-Eyes", "love crush adore"),
            e("🥳", "Partying Face", "party birthday celebrate hype"),
            e("✨", "Sparkles", "magic shine stars clean"),
            e("🎉", "Party Popper", "congrats celebration hooray"),
            et("👍", "Thumbs Up", "ok yes good approve nice"),
            e("🤩", "Star-Struck", "wow amazed hype epic"),
            e("😎", "Smiling Face with Sunglasses", "cool chill vibe"),
            e("🎸", "Guitar", "music song concert rock vibe"),
            e("🎧", "Headphone", "audio music listen beats"),
            e("📸", "Camera with Flash", "photo pic snap shot"),
            e("💯", "Hundred Points", "100 facts real perfect"),
            e("🚀", "Rocket", "launch ship fast space"),
            e("⚡", "High Voltage", "zap fast energy electric"),
            e("💜", "Purple Heart", "love plum violet"),
            e("🥰", "Smiling Face with Hearts", "love cute warm"),
            et("🫶", "Heart Hands", "love thanks appreciate"),
            et("👏", "Clapping Hands", "applause bravo congrats"),
            e("🤝", "Handshake", "deal agree partner"),
            e("☕", "Hot Beverage", "coffee cafe morning"),
            e("🌟", "Glowing Star", "star shine awesome"),
            e("👀", "Eyes", "look watch peek tea"),
            et("🤌", "Pinched Fingers", "chef kiss italian perfect"),
            e("😅", "Grinning Face with Sweat", "phew nervous haha"),
            e("🤯", "Exploding Head", "mind blown shocked wow"),
            e("🎊", "Confetti Ball", "celebrate party win"),
            e("🌈", "Rainbow", "color vibrant prism"),
            e("💥", "Collision", "boom bang impact pow"),
            e("💎", "Gem Stone", "diamond crystal rare"),
        ],
    },
    EmojiCategory {
        id: "smileys",
        symbol: Symbol::MOOD,
        label: "Smileys & Emotion",
        emojis: &[
            e("😀", "Grinning Face", "happy smile joy"),
            e("😃", "Grinning Face with Big Eyes", "happy glad"),
            e("😄", "Grinning Face with Smiling Eyes", "happy laugh"),
            e("😁", "Beaming Face", "grin cheese excited"),
            e("😆", "Grinning Squinting Face", "laugh xd haha"),
            e("🥹", "Face Holding Back Tears", "touched emotional cute"),
            e("😅", "Grinning Face with Sweat", "relief nervous laugh"),
            e("😂", "Face with Tears of Joy", "lol funny crying laugh"),
            e("🤣", "Rolling on the Floor Laughing", "rofl lmao hilarious"),
            e("😊", "Smiling Face with Smiling Eyes", "blush warm happy"),
            e("😇", "Smiling Face with Halo", "angel innocent good"),
            e("🙂", "Slightly Smiling Face", "ok polite smile"),
            e("🙃", "Upside-Down Face", "silly sarcastic"),
            e("😉", "Winking Face", "wink playful flirt"),
            e("😌", "Relieved Face", "calm peaceful chill"),
            e("😍", "Heart-Eyes", "love adore crush"),
            e("🥰", "Smiling Face with Hearts", "affection love warm"),
            e("😘", "Face Blowing a Kiss", "kiss love muah"),
            e("😋", "Face Savoring Food", "yum delicious tasty"),
            e("😜", "Winking Face with Tongue", "playful silly"),
            e("🤪", "Zany Face", "crazy goofy wild"),
            e("🤨", "Face with Raised Eyebrow", "skeptical sus huh"),
            e("🧐", "Face with Monocle", "inspect thinking fancy"),
            e("🤓", "Nerd Face", "geek smart glasses"),
            e("😎", "Sunglasses", "cool chill shades"),
            e("🤩", "Star-Struck", "wow amazed fan"),
            e("🥳", "Partying Face", "party celebrate"),
            e("😏", "Smirking Face", "smug sly"),
            e("😒", "Unamused Face", "meh annoyed"),
            e("😞", "Disappointed Face", "sad down"),
            e("😔", "Pensive Face", "sad thoughtful"),
            e("🥺", "Pleading Face", "please puppy eyes"),
            e("😢", "Crying Face", "sad tear"),
            e("😭", "Loudly Crying Face", "sob tears dramatic"),
            e("😤", "Face with Steam From Nose", "triumph mad huff"),
            e("🤯", "Exploding Head", "mindblown shocked"),
            e("😳", "Flushed Face", "embarrassed shy oops"),
            e("🥵", "Hot Face", "heat spicy sweat"),
            e("🥶", "Cold Face", "freezing chill ice"),
            e("😱", "Face Screaming in Fear", "omg shock gasp"),
            e("🤔", "Thinking Face", "hmm wonder ponder"),
            e("🤫", "Shushing Face", "quiet secret hush"),
            e("🤭", "Face with Hand Over Mouth", "oops giggle"),
            e("🫡", "Saluting Face", "respect yes sir"),
            e("🫠", "Melting Face", "melt awkward heat"),
            e("😴", "Sleeping Face", "zzz tired nap"),
            e("🤤", "Drooling Face", "yum want"),
            e("🤡", "Clown Face", "funny joke"),
        ],
    },
    EmojiCategory {
        id: "gestures",
        symbol: Symbol::WAVING_HAND,
        label: "Gestures & People",
        emojis: &[
            et("👋", "Waving Hand", "hi hello bye wave"),
            et("🤚", "Raised Back of Hand", "stop hand"),
            et("🖐️", "Hand with Fingers Splayed", "five hi"),
            et("✋", "Raised Hand", "stop high five"),
            et("🖖", "Vulcan Salute", "spock live long"),
            et("👌", "OK Hand", "perfect nice ok"),
            et("🤌", "Pinched Fingers", "chef kiss italian"),
            et("🤏", "Pinching Hand", "tiny small little bit"),
            et("✌️", "Victory Hand", "peace two cool"),
            et("🤞", "Crossed Fingers", "luck hope wish"),
            et("🫰", "Hand with Index Finger and Thumb Crossed", "snap finger heart money"),
            et("🤟", "Love-You Gesture", "rock love"),
            et("🤘", "Sign of the Horns", "metal rock concert"),
            et("🤙", "Call Me Hand", "shaka chill surf"),
            et("👈", "Backhand Index Pointing Left", "left point"),
            et("👉", "Backhand Index Pointing Right", "right point"),
            et("👆", "Backhand Index Pointing Up", "up above"),
            et("👇", "Backhand Index Pointing Down", "down below"),
            et("☝️", "Index Pointing Up", "idea wait one"),
            et("👍", "Thumbs Up", "like yes approve good"),
            et("👎", "Thumbs Down", "no dislike bad"),
            et("✊", "Raised Fist", "power solid"),
            et("👊", "Oncoming Fist", "bro fist bump"),
            et("👏", "Clapping Hands", "clap bravo applause"),
            et("🙌", "Raising Hands", "celebrate hooray"),
            et("🫶", "Heart Hands", "love heart appreciate"),
            et("👐", "Open Hands", "hug jazz hands"),
            et("🙏", "Folded Hands", "please thank you pray"),
            et("✍️", "Writing Hand", "write note sign"),
            et("💪", "Flexed Biceps", "strong gym workout power"),
            et("💃", "Woman Dancing", "dance salsa party"),
            et("🕺", "Man Dancing", "dance disco groove"),
        ],
    },
    EmojiCategory {
        id: "hearts",
        symbol: Symbol::FAVORITE,
        label: "Hearts & Flair",
        emojis: &[
            e("❤️", "Red Heart", "love heart"),
            e("🧡", "Orange Heart", "love orange warm"),
            e("💛", "Yellow Heart", "love gold friendship"),
            e("💚", "Green Heart", "love mint emerald"),
            e("💙", "Blue Heart", "love ocean blue"),
            e("💜", "Purple Heart", "love violet plum"),
            e("🩷", "Pink Heart", "love pink blush"),
            e("🩵", "Light Blue Heart", "love sky cyan"),
            e("🖤", "Black Heart", "love dark oled"),
            e("🤍", "White Heart", "love pure clean"),
            e("🤎", "Brown Heart", "love espresso"),
            e("💔", "Broken Heart", "sad heartbreak"),
            e("❤️‍🔥", "Heart on Fire", "passion intense love"),
            e("💓", "Beating Heart", "love heartbeat"),
            e("💗", "Growing Heart", "love swell"),
            e("💖", "Sparkling Heart", "love sparkle"),
            e("💘", "Heart with Arrow", "cupid love"),
            e("💝", "Heart with Ribbon", "gift love"),
            e("💟", "Heart Decoration", "love badge"),
            e("✨", "Sparkles", "shine magic stars"),
            e("🌟", "Glowing Star", "star bright"),
            e("💫", "Dizzy", "shooting star sparkle"),
            e("⚡", "High Voltage", "lightning fast energy"),
            e("🔥", "Fire", "hot flame lit"),
            e("💥", "Collision", "boom impact"),
            e("💯", "Hundred Points", "100 perfect"),
            e("🎉", "Party Popper", "celebrate win"),
            e("🎊", "Confetti Ball", "party"),
            e("🎈", "Balloon", "birthday float"),
            e("🏆", "Trophy", "winner champion award"),
            e("🥇", "1st Place Medal", "gold first win"),
            e("👑", "Crown", "king queen royal"),
        ],
    },
    EmojiCategory {
        id: "nature",
        symbol: Symbol::EMOJI_NATURE,
        label: "Nature & Animals",
        emojis: &[
            e("🐶", "Dog Face", "puppy pet cute"),
            e("🐱", "Cat Face", "kitty meow pet"),
            e("🦊", "Fox", "clever orange animal"),
            e("🐻", "Bear", "cute forest"),
            e("🐼", "Panda", "bear cute"),
            e("🦁", "Lion", "king wild"),
            e("🐸", "Frog", "ribbit green"),
            e("🦋", "Butterfly", "spring flutter blue"),
            e("🐝", "Honeybee", "bee buzz yellow"),
            e("🦄", "Unicorn", "magic fantasy"),
            e("🐙", "Octopus", "ocean sea"),
            e("🐬", "Dolphin", "ocean swim"),
            e("🦅", "Eagle", "fly bird"),
            e("🦉", "Owl", "night wise"),
            e("🌸", "Cherry Blossom", "flower pink spring"),
            e("🌺", "Hibiscus", "flower tropical"),
            e("🌻", "Sunflower", "flower yellow sun"),
            e("🌹", "Rose", "flower red love"),
            e("🌿", "Herb", "leaf plant green"),
            e("🍀", "Four Leaf Clover", "luck green"),
            e("🌵", "Cactus", "desert plant"),
            e("🌴", "Palm Tree", "beach summer"),
            e("🌞", "Sun with Face", "sunny warm"),
            e("🌙", "Crescent Moon", "night sleep"),
            e("⭐", "Star", "night bright"),
            e("☁️", "Cloud", "weather sky"),
            e("🌧️", "Cloud with Rain", "rain weather"),
            e("⛈️", "Cloud with Lightning and Rain", "storm thunder"),
            e("❄️", "Snowflake", "winter cold ice"),
            e("🌊", "Water Wave", "ocean surf sea"),
            e("🌈", "Rainbow", "colors sky"),
            e("🌋", "Volcano", "lava erupt"),
        ],
    },
    EmojiCategory {
        id: "food",
        symbol: Symbol::EMOJI_FOOD_BEVERAGE,
        label: "Food & Drink",
        emojis: &[
            e("🍕", "Pizza", "slice cheese dinner"),
            e("🍔", "Hamburger", "burger fast food"),
            e("🍟", "French Fries", "fries snack"),
            e("🌮", "Taco", "mexican food"),
            e("🌯", "Burrito", "wrap food"),
            e("🍣", "Sushi", "japanese fish roll"),
            e("🍜", "Steaming Bowl", "ramen noodles soup"),
            e("🍝", "Spaghetti", "pasta italian"),
            e("🥐", "Croissant", "bakery breakfast"),
            e("🥞", "Pancakes", "breakfast syrup"),
            e("🧇", "Waffle", "breakfast sweet"),
            e("🍩", "Doughnut", "donut dessert sweet"),
            e("🍪", "Cookie", "snack sweet bake"),
            e("🎂", "Birthday Cake", "cake party"),
            e("🍰", "Shortcake", "cake dessert"),
            e("🍦", "Soft Ice Cream", "ice cream summer"),
            e("🍫", "Chocolate Bar", "candy sweet"),
            e("🍿", "Popcorn", "movie snack"),
            e("🥑", "Avocado", "green healthy toast"),
            e("🍓", "Strawberry", "berry fruit red"),
            e("🍑", "Peach", "fruit sweet"),
            e("🍉", "Watermelon", "summer fruit"),
            e("🍋", "Lemon", "citrus sour yellow"),
            e("☕", "Hot Beverage", "coffee espresso latte"),
            e("🧋", "Bubble Tea", "boba milk tea"),
            e("🍵", "Teacup Without Handle", "matcha green tea"),
            e("🧃", "Beverage Box", "juice drink"),
            e("🥤", "Cup with Straw", "soda drink"),
            e("🍹", "Tropical Drink", "cocktail beach"),
            e("🥂", "Clinking Glasses", "cheers champagne toast"),
            e("🍻", "Clinking Beer Mugs", "cheers beer pub"),
            e("🍷", "Wine Glass", "wine dinner"),
        ],
    },
    EmojiCategory {
        id: "vibes",
        symbol: Symbol::MUSIC_NOTE,
        label: "Music & Vibes",
        emojis: &[
            e("🎵", "Musical Note", "music song"),
            e("🎶", "Musical Notes", "music melody"),
            e("🎧", "Headphone", "audio listen"),
            e("🎤", "Microphone", "sing voice karaoke"),
            e("🎸", "Guitar", "rock indie music"),
            e("🎹", "Musical Keyboard", "piano synth"),
            e("🎷", "Saxophone", "jazz horn"),
            e("🥁", "Drum", "beat rhythm"),
            e("🎺", "Trumpet", "brass music"),
            e("🎻", "Violin", "strings classical"),
            e("🪩", "Mirror Ball", "disco club party"),
            e("🎫", "Ticket", "concert show pass"),
            e("📸", "Camera with Flash", "photo snapshot"),
            e("🎬", "Clapper Board", "movie film action"),
            e("🎨", "Artist Palette", "design paint art"),
            e("🎮", "Video Game", "controller gaming play"),
            e("🕹️", "Joystick", "arcade retro game"),
            e("🎲", "Game Die", "roll board game"),
            e("⚽", "Soccer Ball", "football sport"),
            e("🏀", "Basketball", "hoops sport"),
            e("🎾", "Tennis", "racket sport"),
            e("🛹", "Skateboard", "skate street"),
            e("🌃", "Night with Stars", "city night skyline"),
            e("🌆", "Cityscape at Dusk", "sunset city"),
            e("🚗", "Automobile", "car drive road"),
            e("🚕", "Taxi", "cab ride"),
            e("✈️", "Airplane", "flight travel trip"),
            e("🏖️", "Beach with Umbrella", "vacation summer"),
            e("🏕️", "Camping", "tent outdoors"),
            e("🎡", "Ferris Wheel", "fair park"),
            e("🎆", "Fireworks", "celebrate night"),
            e("🎇", "Sparkler", "glow night"),
        ],
    },
    EmojiCategory {
        id: "tech",
        symbol: Symbol::ROCKET_LAUNCH,
        label: "Tech & Objects",
        emojis: &[
            e("🚀", "Rocket", "ship launch deploy fast"),
            e("🦀", "Crab", "rust programming ferris"),
            e("⚙️", "Gear", "settings engine config"),
            e("💻", "Laptop", "code dev computer"),
            e("🖥️", "Desktop Computer", "monitor pc workstation"),
            e("📱", "Mobile Phone", "android ios smartphone"),
            e("⌨️", "Keyboard", "type code mechanical"),
            e("🖱️", "Computer Mouse", "click pointer"),
            e("🔋", "Battery", "power energy full"),
            e("💡", "Light Bulb", "idea bright tip"),
            e("🔦", "Flashlight", "search beam"),
            e("📌", "Pushpin", "pin save bookmark"),
            e("📎", "Paperclip", "attach file clip"),
            e("📁", "File Folder", "directory project"),
            e("📄", "Page Facing Up", "document file"),
            e("🔒", "Locked", "secure private e2ee encrypt"),
            e("🔑", "Key", "access unlock crypto"),
            e("🛡️", "Shield", "security protect safe"),
            e("🧪", "Test Tube", "experiment lab test"),
            e("🔬", "Microscope", "inspect debug detail"),
            e("📡", "Satellite Antenna", "signal peer p2p network"),
            e("🛰️", "Satellite", "orbit link"),
            e("⏱️", "Stopwatch", "fast benchmark speed"),
            e("📆", "Tear-Off Calendar", "date schedule"),
            e("📍", "Round Pushpin", "location map place"),
            e("🗺️", "World Map", "travel globe"),
            e("🏁", "Chequered Flag", "finish done race"),
            e("✅", "Check Mark Button", "done ok pass yes"),
            e("❌", "Cross Mark", "no cancel error"),
            e("⚠️", "Warning", "alert caution"),
            e("💬", "Speech Balloon", "chat message talk"),
            e("🔔", "Bell", "notify alert ping"),
        ],
    },
];
