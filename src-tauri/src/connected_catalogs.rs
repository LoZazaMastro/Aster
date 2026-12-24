//! Store catalogs obtained with the user's own store sessions (Amazon Games natively, GOG,
//! Battle.net, itch.io, EA, Ubisoft). Epic uses the account session in external_stores.
use crate::store::{Accounts, AppState};
use tauri::AppHandle;
use tokio::sync::Mutex;

static AMAZON: Mutex<()> = Mutex::const_new(());
static GOG: Mutex<()> = Mutex::const_new(());
static BATTLENET: Mutex<()> = Mutex::const_new(());
static ITCH: Mutex<()> = Mutex::const_new(());
static EA: Mutex<()> = Mutex::const_new(());
static UBISOFT: Mutex<()> = Mutex::const_new(());

#[derive(Clone, Copy)]
pub(crate) enum Catalog {
    Amazon,
    Gog,
    BattleNet,
    Itch,
    Ea,
    Ubisoft,
}

impl Catalog {
    pub(crate) fn provider(self) -> &'static str {
        match self {
            Self::Amazon => "amazon",
            Self::Gog => "gog",
            Self::BattleNet => "battlenet",
            Self::Itch => "itch",
            Self::Ea => "ea",
            Self::Ubisoft => "ubisoft",
        }
    }

    pub(crate) fn lock(self) -> &'static Mutex<()> {
        match self {
            Self::Amazon => &AMAZON,
            Self::Gog => &GOG,
            Self::BattleNet => &BATTLENET,
            Self::Itch => &ITCH,
            Self::Ea => &EA,
            Self::Ubisoft => &UBISOFT,
        }
    }

    pub(crate) fn linked(self, accounts: &Accounts) -> bool {
        match self {
            Self::Amazon => accounts.amazon_linked,
            Self::Ea => accounts.linked_catalogs.contains(crate::ea_library::LINKED),
            _ => accounts.linked_catalogs.contains(self.provider()),
        }
    }

    fn set_linked(self, accounts: &mut Accounts, value: bool) {
        match self {
            Self::Amazon => accounts.amazon_linked = value,
            Self::Ea => {
                if value { accounts.linked_catalogs.insert(crate::ea_library::LINKED.into()); }
                else { accounts.linked_catalogs.remove(crate::ea_library::LINKED); }
            }
            _ => {
                if value {
                    accounts.linked_catalogs.insert(self.provider().into());
                } else {
                    accounts.linked_catalogs.remove(self.provider());
                }
            }
        }
    }

    pub(crate) fn connected(state: &AppState, provider: &str) -> Option<Self> {
        let catalog = match provider {
            "amazon" => Self::Amazon,
            "gog" => Self::Gog,
            "battlenet" => Self::BattleNet,
            "itch" => Self::Itch,
            "ea" => Self::Ea,
            "ubisoft" => Self::Ubisoft,
            _ => return None,
        };
        catalog
            .linked(&state.user.lock().unwrap().accounts)
            .then_some(catalog)
    }

    pub(crate) async fn sync(
        self,
        app: &AppHandle,
        state: &AppState,
        interactive: bool,
    ) -> Result<bool, String> {
        self.sync_with_method(app, state, interactive, false).await
    }

    pub(crate) async fn sync_with_method(
        self,
        app: &AppHandle,
        state: &AppState,
        interactive: bool,
        from_playnite: bool,
    ) -> Result<bool, String> {
        let _guard = self.lock().lock().await;
        {
            let user = state.user.lock().unwrap();
            if (self.provider() == "gog" && user.accounts.gog_galaxy_account.is_some())
                || user
                    .accounts
                    .external_store_sessions
                    .contains_key(self.provider())
            {
                return Ok(false);
            }
            if !interactive && !self.linked(&user.accounts) {
                return Ok(false);
            }
        }
        let mut games = match self {
            Self::Amazon => crate::amazon_games::read_collection(app, interactive).await?,
            Self::Gog => {
                crate::store_web_catalog::read_collection(
                    app,
                    crate::store_web_catalog::Store::Gog,
                    interactive,
                )
                .await?
            }
            Self::BattleNet => {
                crate::store_web_catalog::read_collection(
                    app,
                    crate::store_web_catalog::Store::BattleNet,
                    interactive,
                )
                .await?
            }
            Self::Itch => crate::itch_library::read_collection(app, interactive).await?,
            Self::Ea => crate::ea_library::read_collection(app, interactive).await?,
            Self::Ubisoft if from_playnite && interactive => {
                crate::ubisoft_library::read_playnite(app).await?
            }
            Self::Ubisoft => crate::ubisoft_library::read_collection(app, interactive).await?,
        };
        // Serialize the installed snapshot with publication of completed installs and removals.
        let mut cache = state.cache.lock().unwrap();
        if matches!(self, Self::Amazon) {
            for game in &mut games {
                game.managed_install = true;
            }
            crate::store_game_operations::apply_installed(app, &mut games);
        }
        let mut user = state.user.lock().unwrap();
        if (self.provider() == "gog" && user.accounts.gog_galaxy_account.is_some())
            || user
                .accounts
                .external_store_sessions
                .contains_key(self.provider())
        {
            return Ok(false);
        }
        if !self.linked(&user.accounts) {
            self.set_linked(&mut user.accounts, true);
            if let Err(error) = state.save_user_checked(&user) {
                self.set_linked(&mut user.accounts, false);
                return Err(error);
            }
        }
        if matches!(self, Self::Ubisoft) {
            let before = cache.owned_external.get("ubisoft").map_or(0, Vec::len);
            crate::log::info(&format!(
                "ubisoft linked library ({}): {} games before, {} now",
                if from_playnite && interactive { "chosen Playnite library" } else { "Ubisoft Connect's cache or the saved Playnite library" },
                before, games.len()
            ));
        }
        cache.owned_external.insert(self.provider().into(), games);
        state.save_cache(&cache);
        Ok(true)
    }

    pub(crate) async fn disconnect(self, app: &AppHandle, state: &AppState) -> Result<(), String> {
        let _guard = self.lock().lock().await;
        match self {
            Self::Amazon => crate::amazon_games::disconnect(app).await?,
            Self::Gog => {
                crate::store_web_catalog::disconnect(app, crate::store_web_catalog::Store::Gog)
                    .await?
            }
            Self::BattleNet => {
                crate::store_web_catalog::disconnect(
                    app,
                    crate::store_web_catalog::Store::BattleNet,
                )
                .await?
            }
            Self::Itch => crate::itch_library::disconnect(app).await?,
            Self::Ea => crate::ea_library::disconnect(app).await?,
            Self::Ubisoft => crate::ubisoft_library::disconnect(app).await?,
        }
        let mut cache = state.cache.lock().unwrap();
        let mut user = state.user.lock().unwrap();
        self.set_linked(&mut user.accounts, false);
        if matches!(self, Self::Ea) { user.accounts.linked_catalogs.remove("ea"); }
        state.save_user_checked(&user)?;
        cache.owned_external.remove(self.provider());
        state.save_cache(&cache);
        Ok(())
    }
}
