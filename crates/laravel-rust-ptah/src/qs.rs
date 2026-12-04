//! A query string no formato que o PHP le (`parse_str`): `filters[status]=a`,
//! `f[id][]=1&f[id][]=2`, `advanced[0][field]=name`. O cliente (`toQuery` do
//! @ptah-ui/kit) manda o estado da listagem assim; o resultado e um objeto JSON,
//! o mesmo `$request->query()` que o CrudRuntime do PHP recebe.

use serde_json::{Map, Value};

/// `a=1&b[c]=2&d[]=3` → `{"a": "1", "b": {"c": "2"}, "d": ["3"]}`.
pub fn parse(query: &str) -> Value {
    let mut root = Map::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (raw_key, raw_value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = decode(raw_key);
        let value = decode(raw_value);
        let Some((base, path)) = split_key(&key) else { continue };
        insert(&mut root, &base, &path, value);
    }
    Value::Object(root)
}

/// `nome[a][b][]` → (`nome`, [`a`, `b`, ``]). Sem `[`, o caminho e vazio.
fn split_key(key: &str) -> Option<(String, Vec<String>)> {
    let (base, mut rest) = match key.find('[') {
        Some(at) if at > 0 => (key[..at].to_owned(), &key[at..]),
        Some(_) => return None,
        None => return (!key.is_empty()).then(|| (key.to_owned(), Vec::new())),
    };
    let mut path = Vec::new();
    while let Some(stripped) = rest.strip_prefix('[') {
        let Some(end) = stripped.find(']') else { break };
        path.push(stripped[..end].to_owned());
        rest = &stripped[end + 1..];
    }
    // Mais fundo que isso nenhuma tela manda (o PHP corta em max_input_nesting_level).
    if path.len() > 8 {
        return None;
    }
    Some((base, path))
}

fn insert(map: &mut Map<String, Value>, key: &str, path: &[String], value: String) {
    if path.is_empty() {
        map.insert(key.to_owned(), Value::String(value));
        return;
    }
    let slot = map.entry(key.to_owned()).or_insert_with(|| Value::Object(Map::new()));
    insert_into(slot, path, value);
}

fn insert_into(slot: &mut Value, path: &[String], value: String) {
    // Um valor que ja era texto e reaberto como lista/mapa (o PHP sobrescreve).
    if !slot.is_object() {
        *slot = Value::Object(Map::new());
    }
    let Value::Object(map) = slot else { return };
    let head = &path[0];
    // `[]`: o proximo indice numerico (as chaves vao como "0", "1"... e o fim vira lista).
    let key = if head.is_empty() { next_index(map).to_string() } else { head.clone() };
    if path.len() == 1 {
        map.insert(key, Value::String(value));
    } else {
        let child = map.entry(key).or_insert_with(|| Value::Object(Map::new()));
        insert_into(child, &path[1..], value);
    }
}

fn next_index(map: &Map<String, Value>) -> u64 {
    map.keys().filter_map(|k| k.parse::<u64>().ok()).map(|n| n + 1).max().unwrap_or(0)
}

/// Um mapa de chaves 0..n vira lista (o array PHP com indices seguidos).
pub fn listify(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sequential = !map.is_empty() && map.keys().enumerate().all(|(i, k)| k.parse::<usize>().ok() == Some(i));
            let mut items: Vec<(String, Value)> = map.into_iter().map(|(k, v)| (k, listify(v))).collect();
            if sequential {
                Value::Array(items.drain(..).map(|(_, v)| v).collect())
            } else {
                Value::Object(items.into_iter().collect())
            }
        }
        Value::Array(items) => Value::Array(items.into_iter().map(listify).collect()),
        other => other,
    }
}

/// Percent-decoding, com `+` como espaco (application/x-www-form-urlencoded).
pub fn decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push(h * 16 + l);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            other => out.push(other),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn como_o_parse_str_do_php() {
        let q = parse("page=2&filters%5Bstatus%5D=paid&operators[status]=%3D&f[id][]=1&f[id][]=2&advanced[0][field]=name&advanced[0][value]=a+b&filters=");
        let q = listify(q);
        assert_eq!(q["page"], json!("2"));
        assert_eq!(q["operators"]["status"], json!("="));
        assert_eq!(q["f"]["id"], json!(["1", "2"]));
        assert_eq!(q["advanced"][0]["value"], json!("a b"));
        // O mapa esvaziado chega como valor vazio ("os filtros foram limpos").
        assert_eq!(q["filters"], json!(""));
        assert_eq!(decode("%C3%A9%zz%"), "é%zz%");
    }
}
