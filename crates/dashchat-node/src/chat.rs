mod message;
mod validation;
pub use message::*;
pub use validation::*;

use crate::Topic;

pub type ChatId = Topic<crate::topic::kind::Chat>;
pub type GroupChatId = ChatId;
pub type DirectChatId = ChatId;
pub type DeviceGroupId = Topic<crate::topic::kind::DeviceGroup>;
// pub type GroupChatId = Topic<crate::topic::kind::GroupChat>;
// pub type DirectChatId = Topic<crate::topic::kind::DirectChat>;

/// The space both sides of a direct chat settle on when each requested
/// contact in its own: one picked by a hash of the whole set, so no space id
/// wins by itself and the pick does not depend on the order spaces are given.
pub fn preferred_direct_chat_id(spaces: &[DirectChatId]) -> Option<DirectChatId> {
    let mut spaces = spaces.to_vec();
    spaces.sort();
    spaces.dedup();
    if spaces.is_empty() {
        return None;
    }
    let mut hasher = blake3::Hasher::new();
    for space in &spaces {
        hasher.update(space.as_bytes());
    }
    let seed = u64::from_le_bytes(hasher.finalize().as_bytes()[..8].try_into().unwrap());
    Some(spaces[(seed % spaces.len() as u64) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_direct_chat_id_of_none_is_none() {
        assert_eq!(preferred_direct_chat_id(&[]), None);
    }

    #[test]
    fn preferred_direct_chat_id_of_one_is_that_one() {
        let space = DirectChatId::random();
        assert_eq!(preferred_direct_chat_id(&[space]), Some(space));
    }

    #[test]
    fn preferred_direct_chat_id_ignores_order() {
        for _ in 0..100 {
            let [a, b, c] = std::array::from_fn(|_| DirectChatId::random());
            let preferred = preferred_direct_chat_id(&[a, b, c]);
            assert!(preferred.is_some_and(|p| [a, b, c].contains(&p)));
            for permutation in [[a, c, b], [b, a, c], [b, c, a], [c, a, b], [c, b, a]] {
                assert_eq!(preferred_direct_chat_id(&permutation), preferred);
            }
        }
    }

    #[test]
    fn preferred_direct_chat_id_does_not_favor_the_smaller_id() {
        let smaller_wins = (0..1000)
            .filter(|_| {
                let [a, b] = std::array::from_fn(|_| DirectChatId::random());
                preferred_direct_chat_id(&[a, b]) == Some(a.min(b))
            })
            .count();
        assert!((400..600).contains(&smaller_wins), "{smaller_wins}");
    }
}
