use crate::config::Config;

pub fn is_allowed(config: &Config, user_id: i64) -> bool {
    config
        .allowed
        .as_ref()
        .is_none_or(|ids| ids.contains(&user_id))
}
