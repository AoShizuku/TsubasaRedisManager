use crate::error::{AppError, AppResult, ErrorCode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct KeyDumpCsvRow {
    pub(super) key: Vec<u8>,
    pub(super) payload: Vec<u8>,
    pub(super) ttl: i64,
}

pub(super) fn parse_key_dump_csv_line(line: &str) -> AppResult<KeyDumpCsvRow> {
    let parts = line.trim_end_matches('\r').split(',').collect::<Vec<_>>();
    if parts.len() != 3 {
        return Err(AppError::coded(ErrorCode::ImportCsvColumnCount).into());
    }
    let key = decode_hex(parts[0], ErrorCode::ImportCsvInvalidKey)?;
    let payload = decode_hex(parts[1], ErrorCode::ImportCsvInvalidPayload)?;
    let ttl = parts[2]
        .parse::<i64>()
        .map_err(|_| AppError::from(AppError::coded(ErrorCode::ImportCsvInvalidTtl)))?;
    let ttl = normalize_import_ttl_for_restore(ttl)?;
    Ok(KeyDumpCsvRow { key, payload, ttl })
}

pub(super) fn format_key_dump_csv_line(key: &[u8], payload: &[u8], ttl: i64) -> String {
    format!("{},{},{}", encode_hex(key), encode_hex(payload), ttl)
}

pub(super) fn normalize_export_ttl_for_csv(ttl: i64) -> AppResult<i64> {
    match ttl {
        ttl if ttl >= 0 => Ok(ttl),
        -1 => Ok(0),
        -2 => Err(AppError::TaskInvalidRequest(
            "Key is not exportable because it no longer exists".into(),
        )),
        _ => Err(AppError::TaskInvalidRequest(
            "Invalid key TTL for export".into(),
        )),
    }
}

fn normalize_import_ttl_for_restore(ttl: i64) -> AppResult<i64> {
    match ttl {
        ttl if ttl >= 0 => Ok(ttl),
        -1 => Ok(0),
        _ => Err(AppError::coded(ErrorCode::ImportCsvInvalidTtl).into()),
    }
}

/// `invalid` 是这一列坏了时报的 code：行格式错是用户的文件出了问题，要说清是哪一列。
fn decode_hex(value: &str, invalid: ErrorCode) -> AppResult<Vec<u8>> {
    let bytes = value.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(AppError::coded(invalid).into());
    }
    let mut decoded = Vec::with_capacity(bytes.len() / 2);
    for [high, low] in bytes.as_chunks::<2>().0 {
        let high = decode_hex_nibble(*high, invalid)?;
        let low = decode_hex_nibble(*low, invalid)?;
        decoded.push((high << 4) | low);
    }
    Ok(decoded)
}

fn decode_hex_nibble(value: u8, invalid: ErrorCode) -> AppResult<u8> {
    match value {
        b'0'..=b'9' => Ok(value - b'0'),
        b'a'..=b'f' => Ok(value - b'a' + 10),
        b'A'..=b'F' => Ok(value - b'A' + 10),
        _ => Err(AppError::coded(invalid).into()),
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::{format_key_dump_csv_line, parse_key_dump_csv_line};
    use crate::error::ErrorCode;

    #[test]
    fn parses_and_formats_legacy_key_dump_csv_lines() {
        let row = parse_key_dump_csv_line("757365723a31,000102ff,1500").unwrap();
        assert_eq!(row.key, b"user:1".to_vec());
        assert_eq!(row.payload, vec![0, 1, 2, 255]);
        assert_eq!(row.ttl, 1500);

        assert_eq!(
            format_key_dump_csv_line(b"user:1", &[0, 1, 2, 255], 1500),
            "757365723a31,000102ff,1500"
        );
    }

    #[test]
    fn rejects_invalid_key_dump_csv_lines_without_file_contents_in_error() {
        let payload = parse_key_dump_csv_line("not-hex,00,0")
            .unwrap_err()
            .payload();

        assert_eq!(payload.code, "import.csv_invalid_key");
        assert!(payload.args.is_empty());
        assert_eq!(payload.detail, None);

        let columns = parse_key_dump_csv_line("00,00").unwrap_err();
        assert_eq!(columns.code(), ErrorCode::ImportCsvColumnCount);
        let payload = parse_key_dump_csv_line("00,zz,0").unwrap_err();
        assert_eq!(payload.code(), ErrorCode::ImportCsvInvalidPayload);
    }

    #[test]
    fn import_csv_maps_legacy_persistent_ttl_and_rejects_invalid_negative_ttl() {
        let row = parse_key_dump_csv_line("757365723a31,00,-1").unwrap();
        assert_eq!(row.key, b"user:1".to_vec());
        assert_eq!(row.payload, vec![0]);
        assert_eq!(row.ttl, 0);

        let err = parse_key_dump_csv_line("757365723a31,00,-2").unwrap_err();
        assert_eq!(err.payload().code, "import.csv_invalid_ttl");
    }

    #[test]
    fn non_ascii_invalid_hex_returns_sanitized_error_without_panic() {
        let err = parse_key_dump_csv_line("中a,00,0").unwrap_err();

        assert_eq!(err.payload().code, "import.csv_invalid_key");
    }
}
