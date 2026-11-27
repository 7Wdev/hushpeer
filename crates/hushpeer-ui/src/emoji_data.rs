//! Curated categorized Emoji Selector data for the Material 3 Expressive Composer.

pub struct EmojiCategory {
    pub id: &'static str,
    pub icon: &'static str,
    pub label: &'static str,
    pub emojis: &'static [&'static str],
}

pub const EMOJI_CATEGORIES: [EmojiCategory; 6] = [
    EmojiCategory {
        id: "popular",
        icon: "★",
        label: "Popular",
        emojis: &[
            "❤️", "🔥", "🙌", "😍", "😂", "🥳", "✨", "🎉",
            "👍", "🤩", "😎", "🎶", "🎧", "📸", "💯", "🚀",
            "⚡", "💜", "🥰", "🫶", "👏", "🤝", "☕", "🌟",
            "👀", "🤌", "😅", "🤯", "🎊", "🌈", "💥", "💎",
        ],
    },
    EmojiCategory {
        id: "smileys",
        icon: "😊",
        label: "Smileys",
        emojis: &[
            "😀", "😄", "😁", "😆", "🥹", "😅", "😂", "🤣",
            "😊", "😇", "🙂", "😉", "😌", "😍", "🥰", "😘",
            "😋", "😜", "🤪", "🤨", "🧐", "🤓", "😎", "🤩",
            "🥳", "😏", "😒", "😞", "😔", "🥺", "😢", "😭",
            "😤", "🤯", "😳", "🥵", "🥶", "😱", "🤔", "🤫",
        ],
    },
    EmojiCategory {
        id: "hands",
        icon: "🙌",
        label: "Gestures",
        emojis: &[
            "👍", "👎", "👌", "🤌", "🤏", "✌️", "🤞", "🤟",
            "🤘", "🤙", "👈", "👉", "👆", "👇", "☝️", "👋",
            "🤚", "🖐️", "✋", "🖖", "👏", "🙌", "🫶", "👐",
            "🤲", "🤝", "🙏", "✍️", "💪", "🦾", "💃", "🕺",
        ],
    },
    EmojiCategory {
        id: "hearts",
        icon: "❤️",
        label: "Hearts & Flair",
        emojis: &[
            "❤️", "🧡", "💛", "💚", "💙", "💜", "🖤", "🤍",
            "🩷", "🩵", "🤎", "💔", "❤️‍🔥", "💓", "💗", "💖",
            "💘", "💝", "💟", "✨", "🌟", "💫", "⚡", "🔥",
            "💥", "💢", "💯", "🎉", "🎊", "🎈", "🏆", "🥇",
        ],
    },
    EmojiCategory {
        id: "vibes",
        icon: "🎶",
        label: "Music & Vibes",
        emojis: &[
            "🎵", "🎶", "🎧", "🎤", "🎸", "🎹", "🎷", "🥁",
            "🎺", "🎻", "🪩", "🎫", "📸", "🎬", "🎨", "🌃",
            "🌆", "🚗", "🚕", "🍹", "🥂", "🍕", "🌮", "🍣",
            "🍩", "☕", "🧋", "🍦", "🍰", "🌙", "⭐", "🌊",
        ],
    },
    EmojiCategory {
        id: "objects",
        icon: "🚀",
        label: "Tech & Tools",
        emojis: &[
            "🚀", "🦀", "⚙️", "💻", "🖥️", "📱", "⌨️", "🖱️",
            "🔋", "💡", "🔦", "📌", "📎", "📁", "📄", "🔒",
            "🔑", "🧪", "🔬", "📡", "🛰️", "⏱️", "📆", "📍",
            "🗺️", "🏁", "✅", "❌", "⚠️", "💬", "🔔", "🔮",
        ],
    },
];
