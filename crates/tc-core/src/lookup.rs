//! Crear chats nuevos (S36): qué se puede buscar fuera de los contactos (`@usuario`, enlace
//! `t.me/usuario` o número de teléfono) y límites de un grupo básico.

/// Miembros como máximo de un grupo básico (contándome a mí), como en Telegram.
pub const BASIC_GROUP_MAX_MEMBERS: usize = 200;
/// Caracteres como máximo del nombre de un grupo.
pub const GROUP_TITLE_MAX_CHARS: usize = 128;

/// Lo que se le pide a la red para encontrar a alguien que no está en los contactos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// Nombre de usuario sin la `@` (5–32 caracteres: letras, cifras y `_`, empieza por letra).
    Username(String),
    /// Solo las cifras, sin `+` ni separadores (7–15 cifras).
    Phone(String),
}

/// Interpreta lo escrito en el buscador de «Nuevo chat». `None` si no parece ni un `@usuario` (o
/// enlace `t.me/…`) ni un teléfono (7–15 cifras, con o sin `+` y separadores). Un nombre suelto («lucia»)
/// no cuenta: se filtra solo entre los contactos.
pub fn parse_lookup(q: &str) -> Option<Lookup> {
    let q = q.trim();
    let link = ["https://t.me/", "http://t.me/", "t.me/"].iter().find_map(|p| q.strip_prefix(p));
    if let Some(name) = q.strip_prefix('@').or(link) {
        let name = name.trim_end_matches('/');
        return valid_username(name).then(|| Lookup::Username(name.to_string()));
    }
    let body = q.strip_prefix('+').unwrap_or(q);
    if !body.chars().all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-' | '(' | ')' | '.')) {
        return None;
    }
    let digits: String = body.chars().filter(char::is_ascii_digit).collect();
    (7..=15).contains(&digits.len()).then_some(Lookup::Phone(digits))
}

/// Reglas de nombre de usuario de Telegram (5–32, `[A-Za-z0-9_]`, empieza por letra, sin `_` final).
pub fn valid_username(s: &str) -> bool {
    let n = s.chars().count();
    (5..=32).contains(&n)
        && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !s.ends_with('_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames_links_and_phones() {
        assert_eq!(parse_lookup("@carmen_vidal"), Some(Lookup::Username("carmen_vidal".into())));
        assert_eq!(parse_lookup("  https://t.me/carmen_vidal/ "), Some(Lookup::Username("carmen_vidal".into())));
        assert_eq!(parse_lookup("t.me/Carmen5"), Some(Lookup::Username("Carmen5".into())));
        assert_eq!(parse_lookup("+34 600 11-12-22"), Some(Lookup::Phone("34600111222".into())));
        assert_eq!(parse_lookup("600111222"), Some(Lookup::Phone("600111222".into())));
        // Nombres sueltos, @ cortos o mal formados y números cortos no salen a la red.
        for q in ["lucia", "@ana", "@1abcde", "@abc_de_", "@con espacio", "+34", "12345", "", "@", "+1 (555) abc"] {
            assert_eq!(parse_lookup(q), None, "{q}");
        }
    }
}
