//! Words for pairing codes (6 words, 48 bits) and the 4-word check shown on
//! both screens. 256 short, distinct English words, one byte each.

use anyhow::{Result, bail};

pub const WORDS: [&str; 256] = [
    "acid", "acorn", "actor", "adobe", "agent", "alarm", "album", "alley", "amber", "angle",
    "apple", "april", "apron", "arena", "armor", "arrow", "atlas", "attic", "audio", "avocado",
    "bacon", "badge", "bagel", "baker", "bamboo", "banjo", "barn", "basin", "beach", "beard",
    "bell", "bench", "berry", "bike", "birch", "bison", "blade", "blank", "blimp", "board",
    "bolt", "bonus", "boot", "brass", "bread", "brick", "brook", "brush", "bucket", "bugle",
    "cabin", "cable", "cactus", "camel", "candy", "canoe", "cargo", "carpet", "castle", "cedar",
    "chalk", "chess", "chili", "cider", "cinema", "circle", "clay", "cliff", "clock", "cloud",
    "cobra", "cocoa", "comet", "coral", "cotton", "crane", "crayon", "cricket", "crown", "cube",
    "daisy", "dance", "delta", "denim", "desert", "diary", "dingo", "disco", "dock", "dolphin",
    "donut", "dragon", "drum", "duck", "dune", "eagle", "easel", "echo", "elbow", "elm",
    "ember", "engine", "fabric", "falcon", "fawn", "feather", "fern", "ferry", "fiddle", "field",
    "flag", "flame", "flute", "forest", "fossil", "fox", "frog", "galaxy", "garden", "garlic",
    "gecko", "giant", "ginger", "glacier", "glove", "goat", "gold", "grape", "gravel", "guitar",
    "hammer", "harbor", "harp", "hazel", "helmet", "heron", "hill", "honey", "hotel", "husky",
    "igloo", "index", "ink", "iris", "island", "ivory", "jacket", "jaguar", "jam", "jelly",
    "jet", "jewel", "judge", "juice", "jungle", "kayak", "kettle", "kite", "kiwi", "koala",
    "label", "ladder", "lagoon", "lamp", "lantern", "laser", "lemon", "lily", "lion", "lizard",
    "lobster", "locket", "lotus", "magnet", "mango", "maple", "marble", "meadow", "melon", "meteor",
    "mint", "mirror", "mitten", "moose", "mosaic", "motor", "mule", "museum", "nectar", "needle",
    "nest", "noodle", "nutmeg", "oasis", "ocean", "olive", "onion", "opal", "orbit", "orchid",
    "otter", "oven", "owl", "paddle", "panda", "paper", "parrot", "peach", "pebble", "pepper",
    "piano", "pillow", "pine", "pirate", "planet", "plum", "pocket", "pony", "potato", "prism",
    "pumpkin", "puzzle", "quartz", "quill", "rabbit", "radar", "radio", "raven", "reef", "rhino",
    "ribbon", "river", "robot", "rocket", "saddle", "salmon", "sandal", "satin", "scarf", "shell",
    "silver", "sketch", "sled", "snail", "sock", "spider", "spoon", "squid", "stamp", "starfish",
    "stone", "sugar", "summit", "swan", "tiger", "tulip",
];

pub fn word(b: u8) -> &'static str {
    WORDS[b as usize]
}

pub fn encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| word(*b)).collect::<Vec<_>>().join(" ")
}

/// Parse words back into bytes. Case and extra spaces are ignored.
pub fn decode(s: &str) -> Result<Vec<u8>> {
    s.split(|c: char| c.is_whitespace() || c == '-')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let w = w.to_ascii_lowercase();
            match WORDS.iter().position(|x| *x == w) {
                Some(i) => Ok(i as u8),
                None => bail!("{w:?} is not a pairing word"),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn list_is_256_distinct() {
        assert_eq!(WORDS.iter().collect::<HashSet<_>>().len(), 256);
    }

    #[test]
    fn round_trip() {
        let b = [0u8, 1, 127, 128, 254, 255];
        assert_eq!(decode(&encode(&b)).unwrap(), b);
        assert_eq!(decode("  ACID-acorn ").unwrap(), vec![0, 1]);
        assert!(decode("acid zebra").is_err());
    }
}
