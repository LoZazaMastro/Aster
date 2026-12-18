use crate::model::{Achievement, Game};
use crate::{rpcs3_trophies, shadps4_trophies, vita3k_trophies, xenia_achievements};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Rpcs3,
    ShadPs4,
    Vita3k,
    Xenia,
}

impl Provider {
    pub(crate) fn for_game(game: &Game) -> Option<Self> {
        if game.source != "custom" || game.is_app() {
            return None;
        }
        [
            (rpcs3_trophies::is_rpcs3 as fn(&Game) -> bool, Self::Rpcs3),
            (shadps4_trophies::is_shadps4, Self::ShadPs4),
            (vita3k_trophies::is_vita3k, Self::Vita3k),
            (xenia_achievements::is_xenia, Self::Xenia),
        ]
        .iter()
        .find_map(|(matches, provider)| matches(game).then_some(*provider))
    }

    pub(crate) fn list(self, game: &Game, rpcs3_folder: &str) -> Result<Vec<Achievement>, String> {
        match self {
            Self::Rpcs3 => rpcs3_trophies::get(game, rpcs3_folder),
            Self::ShadPs4 => shadps4_trophies::get(game),
            Self::Vita3k => vita3k_trophies::get(game),
            Self::Xenia => xenia_achievements::get(game),
        }
    }
}
