//! Lectura mínima de Server-Sent Events: solo las líneas `data:`, que es lo que usan las APIs de
//! chat. Un evento con varias líneas `data:` no aparece en ellas.

/// Junta los bytes que llegan en trozos y entrega las líneas completas. Corta por bytes y no por
/// texto, porque un trozo puede terminar en medio de una letra de varios bytes (á, ñ).
#[derive(Default)]
pub struct LineBuffer {
    pending: Vec<u8>,
}

impl LineBuffer {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.pending.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(end) = self.pending.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            lines.push(line.trim_end_matches(['\n', '\r']).to_owned());
        }
        lines
    }

    /// Entrega lo que quedó sin `\n` al cerrarse el stream. Un servidor puede cerrar justo después
    /// de la última línea `data:` sin terminarla; sin esto esa línea se perdería en silencio y la
    /// traducción quedaría cortada. `None` si no quedó nada.
    pub fn finish(&mut self) -> Option<String> {
        if self.pending.is_empty() {
            return None;
        }
        let line = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        Some(line.trim_end_matches('\r').to_owned())
    }
}

/// El contenido de una línea `data:`, o `None` si es otra cosa (comentario, `event:`, vacía).
pub fn data(line: &str) -> Option<&str> {
    let value = line.strip_prefix("data:")?;
    Some(value.strip_prefix(' ').unwrap_or(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_lines_split_across_chunks_and_multibyte_letters() {
        let mut buffer = LineBuffer::default();
        let bytes = "data: añ\r\n\ndata: [DONE]\n".as_bytes();
        // Corta en medio de la ñ (dos bytes).
        let split = "data: a".len() + 1;
        assert!(buffer.push(&bytes[..split]).is_empty());
        assert_eq!(
            buffer.push(&bytes[split..]),
            ["data: añ", "", "data: [DONE]"]
        );
    }

    #[test]
    fn finish_returns_the_last_line_without_a_newline() {
        let mut buffer = LineBuffer::default();
        assert_eq!(buffer.push(b"data: uno\ndata: dos"), ["data: uno"]);
        assert_eq!(buffer.finish().as_deref(), Some("data: dos"));
        // Ya se entregó: no se repite.
        assert_eq!(buffer.finish(), None);
    }

    #[test]
    fn finish_is_empty_when_the_stream_ended_on_a_newline() {
        let mut buffer = LineBuffer::default();
        assert_eq!(buffer.push(b"data: uno\r\n"), ["data: uno"]);
        assert_eq!(buffer.finish(), None);
        assert_eq!(LineBuffer::default().finish(), None);
    }

    #[test]
    fn finish_handles_a_trailing_carriage_return_and_multibyte_text() {
        let mut buffer = LineBuffer::default();
        assert!(buffer.push("data: añ\r".as_bytes()).is_empty());
        assert_eq!(buffer.finish().as_deref(), Some("data: añ"));
    }

    #[test]
    fn reads_only_data_lines() {
        assert_eq!(data("data: {}"), Some("{}"));
        assert_eq!(data("data:{}"), Some("{}"));
        assert_eq!(data(": ping"), None);
        assert_eq!(data("event: message"), None);
    }
}
