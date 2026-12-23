//! Filtro y orden de lectura de las regiones que detecta PaddleOCR.
//!
//! Lógica pura, sin ONNX: lo que el banco de pruebas (decisión 0011) midió como `geo_f`. El orden
//! que trae `oar-ocr` por defecto dejaba el CER en 12 %; agrupar por solapamiento vertical lo
//! bajó a 0 %.

use nawisimi_ocr_protocol::Line;

/// Confianza mínima de una región. Por debajo, PaddleOCR suele estar leyendo ruido (un borde, un
/// ícono); el banco de pruebas lo midió con 0,6.
pub const MIN_CONFIDENCE: f32 = 0.6;

/// Fracción de la altura de la menor de dos cajas que deben compartir en vertical para que sean
/// de la misma línea.
const SAME_ROW_OVERLAP: f32 = 0.5;

/// Una fila se parte en dos cuando el hueco horizontal entre dos regiones seguidas supera esta
/// cantidad de veces la altura de la línea. Entre palabras el hueco es una fracción de la altura
/// (y en un menú, una o dos veces); entre dos columnas de texto, mucho más. Sin esto, dos columnas
/// con las líneas a la misma altura salen mezcladas en una sola línea.
const COLUMN_GAP_FACTOR: f32 = 3.0;

/// Una región de texto detectada y leída. La caja está en píxeles de la imagen que se analizó
/// (la ampliada).
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    pub text: String,
    pub confidence: f32,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Region {
    fn height(&self) -> f32 {
        self.y1 - self.y0
    }
}

/// ¿Vale la pena conservar la región? Confianza suficiente, al menos una letra o un dígito (un
/// guion suelto no es texto que traducir) y una caja con área.
pub fn keep(region: &Region) -> bool {
    let finite = [region.x0, region.y0, region.x1, region.y1]
        .iter()
        .all(|value| value.is_finite());
    finite
        && region.x1 > region.x0
        && region.y1 > region.y0
        && region.confidence >= MIN_CONFIDENCE
        && region.text.chars().any(char::is_alphanumeric)
}

/// Una línea en construcción: su altura crece con cada región que se le une.
struct Row {
    y0: f32,
    y1: f32,
    regions: Vec<Region>,
}

impl Row {
    fn accepts(&self, region: &Region) -> bool {
        let overlap = region.y1.min(self.y1) - region.y0.max(self.y0);
        overlap > SAME_ROW_OVERLAP * region.height().min(self.y1 - self.y0)
    }
}

/// Agrupa las regiones en líneas, de arriba abajo y cada una de izquierda a derecha, y las pasa a
/// los píxeles de la imagen original (`scale` es cuánto se amplió, o se redujo si es menor que 1;
/// `width` y `height`, el tamaño de la original).
/// Una línea une los textos con un espacio y su caja abarca todas sus regiones. Si una fila tiene un
/// hueco mayor que [`COLUMN_GAP_FACTOR`] veces la altura de la línea, se parte en una línea por
/// tramo: las columnas salen como líneas separadas, en el orden de lectura fila por fila (primero
/// el tramo de la izquierda y después el de la derecha, y luego la fila siguiente).
pub fn to_lines(mut regions: Vec<Region>, scale: f32, width: u32, height: u32) -> Vec<Line> {
    regions.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    let mut rows: Vec<Row> = Vec::new();
    for region in regions {
        match rows.iter_mut().find(|row| row.accepts(&region)) {
            Some(row) => {
                row.y0 = row.y0.min(region.y0);
                row.y1 = row.y1.max(region.y1);
                row.regions.push(region);
            }
            None => rows.push(Row {
                y0: region.y0,
                y1: region.y1,
                regions: vec![region],
            }),
        }
    }
    rows.sort_by(|a, b| a.y0.total_cmp(&b.y0));

    rows.into_iter()
        .flat_map(|mut row| {
            row.regions.sort_by(|a, b| a.x0.total_cmp(&b.x0));
            split_at_wide_gaps(row.regions)
        })
        .map(|regions| {
            let bounds = regions.iter().fold(
                (f32::MAX, f32::MAX, f32::MIN, f32::MIN),
                |(x0, y0, x1, y1), region| {
                    (
                        x0.min(region.x0),
                        y0.min(region.y0),
                        x1.max(region.x1),
                        y1.max(region.y1),
                    )
                },
            );
            let text = regions
                .iter()
                .map(|region| region.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let (x, y, line_width, line_height) = original_box(bounds, scale, width, height);
            Line {
                text,
                x,
                y,
                width: line_width,
                height: line_height,
            }
        })
        .collect()
}

/// Parte una fila (regiones ordenadas por `x0`) donde el hueco horizontal supera
/// [`COLUMN_GAP_FACTOR`] veces la altura media de sus regiones. El hueco se mide contra el borde
/// derecho más lejano de lo anterior, así que unas regiones que se pisan no parten nada.
fn split_at_wide_gaps(regions: Vec<Region>) -> Vec<Vec<Region>> {
    let mean_height = regions.iter().map(Region::height).sum::<f32>() / regions.len().max(1) as f32;
    let max_gap = COLUMN_GAP_FACTOR * mean_height;
    let mut segments: Vec<Vec<Region>> = Vec::new();
    let mut right = f32::MIN;
    for region in regions {
        let starts_new = segments.is_empty() || region.x0 - right > max_gap;
        right = if starts_new {
            region.x1
        } else {
            right.max(region.x1)
        };
        match segments.last_mut() {
            Some(segment) if !starts_new => segment.push(region),
            _ => segments.push(vec![region]),
        }
    }
    segments
}

/// Pasa una caja (izquierda, arriba, derecha, abajo) de la imagen ampliada a la original, redondea
/// hacia afuera para no cortar letras y la recorta a la imagen. Devuelve `(x, y, ancho, alto)`.
fn original_box(
    (left, top, right, bottom): (f32, f32, f32, f32),
    factor: f32,
    width: u32,
    height: u32,
) -> (u32, u32, u32, u32) {
    // Los casts de f32 a u32 saturan: un negativo o NaN queda en 0.
    let x0 = ((left / factor).floor() as u32).min(width);
    let y0 = ((top / factor).floor() as u32).min(height);
    let x1 = ((right / factor).ceil() as u32).min(width);
    let y1 = ((bottom / factor).ceil() as u32).min(height);
    (x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(text: &str, x0: f32, y0: f32, x1: f32, y1: f32) -> Region {
        Region {
            text: text.into(),
            confidence: 0.9,
            x0,
            y0,
            x1,
            y1,
        }
    }

    fn texts(lines: &[Line]) -> Vec<&str> {
        lines.iter().map(|line| line.text.as_str()).collect()
    }

    #[test]
    fn keeps_the_confidence_threshold_and_drops_what_is_below() {
        let mut region = region("hola", 0.0, 0.0, 10.0, 10.0);
        region.confidence = MIN_CONFIDENCE;
        assert!(keep(&region));
        region.confidence = 0.59;
        assert!(!keep(&region));
        region.confidence = f32::NAN;
        assert!(!keep(&region));
    }

    #[test]
    fn drops_regions_without_letters_or_digits_or_without_area() {
        assert!(keep(&region("año 2", 0.0, 0.0, 10.0, 10.0)));
        assert!(keep(&region("7", 0.0, 0.0, 10.0, 10.0)));
        assert!(!keep(&region("—", 0.0, 0.0, 10.0, 10.0)));
        assert!(!keep(&region("...", 0.0, 0.0, 10.0, 10.0)));
        assert!(!keep(&region("", 0.0, 0.0, 10.0, 10.0)));
        assert!(!keep(&region("a", 5.0, 0.0, 5.0, 10.0)));
        assert!(!keep(&region("a", 0.0, 9.0, 10.0, 3.0)));
        assert!(!keep(&region("a", f32::NAN, 0.0, 10.0, 10.0)));
        assert!(!keep(&region("a", 0.0, 0.0, f32::INFINITY, 10.0)));
    }

    #[test]
    fn orders_one_row_from_left_to_right_whatever_the_input_order() {
        let lines = to_lines(
            vec![
                region("tres", 200.0, 10.0, 260.0, 30.0),
                region("uno", 0.0, 12.0, 50.0, 32.0),
                region("dos", 100.0, 9.0, 150.0, 29.0),
            ],
            1.0,
            400,
            100,
        );
        assert_eq!(texts(&lines), ["uno dos tres"]);
        assert_eq!((lines[0].x, lines[0].y), (0, 9));
        assert_eq!((lines[0].width, lines[0].height), (260, 23));
    }

    #[test]
    fn orders_rows_from_top_to_bottom() {
        let lines = to_lines(
            vec![
                region("abajo", 0.0, 100.0, 80.0, 120.0),
                region("arriba", 0.0, 0.0, 80.0, 20.0),
                region("medio izq", 0.0, 50.0, 40.0, 70.0),
                region("medio der", 60.0, 52.0, 120.0, 72.0),
            ],
            1.0,
            200,
            200,
        );
        assert_eq!(texts(&lines), ["arriba", "medio izq medio der", "abajo"]);
    }

    #[test]
    fn a_small_vertical_overlap_does_not_join_two_rows() {
        // Comparten 4 de 20 píxeles (menos de la mitad de la menor): son líneas distintas.
        let lines = to_lines(
            vec![
                region("primera", 0.0, 0.0, 80.0, 20.0),
                region("segunda", 90.0, 16.0, 170.0, 36.0),
            ],
            1.0,
            200,
            100,
        );
        assert_eq!(texts(&lines), ["primera", "segunda"]);
        // Con 12 de 20 sí son la misma.
        let lines = to_lines(
            vec![
                region("primera", 0.0, 0.0, 80.0, 20.0),
                region("segunda", 90.0, 8.0, 170.0, 28.0),
            ],
            1.0,
            200,
            100,
        );
        assert_eq!(texts(&lines), ["primera segunda"]);
    }

    #[test]
    fn boxes_go_back_to_the_original_image_rounding_outwards() {
        // Ampliada 2x: (21, 11)..(41, 21) -> (10, 5)..(21, 11) en la original.
        let lines = to_lines(vec![region("a", 21.0, 11.0, 41.0, 21.0)], 2.0, 100, 50);
        assert_eq!(
            (lines[0].x, lines[0].y, lines[0].width, lines[0].height),
            (10, 5, 11, 6)
        );
    }

    #[test]
    fn boxes_are_clamped_to_the_image() {
        let lines = to_lines(vec![region("a", -10.0, -4.0, 500.0, 300.0)], 2.0, 100, 50);
        assert_eq!(
            (lines[0].x, lines[0].y, lines[0].width, lines[0].height),
            (0, 0, 100, 50)
        );
        // Una caja fuera de la imagen queda sin área en vez de desbordar.
        let lines = to_lines(vec![region("a", 900.0, 900.0, 950.0, 950.0)], 2.0, 100, 50);
        assert_eq!((lines[0].width, lines[0].height), (0, 0));
    }

    #[test]
    fn no_regions_give_no_lines() {
        assert!(to_lines(Vec::new(), 2.0, 10, 10).is_empty());
    }

    #[test]
    fn two_columns_at_the_same_heights_stay_apart() {
        // Dos columnas de 3 líneas (20 px de alto) separadas por 200 px: más de 3 veces el alto.
        let mut regions = Vec::new();
        for (index, y) in [0.0, 30.0, 60.0].into_iter().enumerate() {
            regions.push(region(&format!("izq {index}"), 0.0, y, 150.0, y + 20.0));
            regions.push(region(
                &format!("der {index}"),
                350.0,
                y + 1.0,
                500.0,
                y + 21.0,
            ));
        }
        let lines = to_lines(regions, 1.0, 600, 100);
        // Una línea por tramo, fila por fila.
        assert_eq!(
            texts(&lines),
            ["izq 0", "der 0", "izq 1", "der 1", "izq 2", "der 2"]
        );
        // Cada línea conserva su propia caja.
        assert_eq!((lines[0].x, lines[0].width), (0, 150));
        assert_eq!((lines[1].x, lines[1].width), (350, 150));
    }

    #[test]
    fn words_of_a_line_and_menu_items_are_not_split() {
        // Palabras con huecos de 6 px y un menú con huecos de 40 px (2 veces el alto de 20 px).
        let lines = to_lines(
            vec![
                region("Archivo", 0.0, 0.0, 80.0, 20.0),
                region("Editar", 120.0, 0.0, 190.0, 20.0),
                region("Ver", 230.0, 0.0, 260.0, 20.0),
                region("y", 266.0, 0.0, 276.0, 20.0),
            ],
            1.0,
            400,
            50,
        );
        assert_eq!(texts(&lines), ["Archivo Editar Ver y"]);
    }

    #[test]
    fn the_gap_must_be_larger_than_three_line_heights_to_split() {
        let pair = |gap: f32| {
            to_lines(
                vec![
                    region("a", 0.0, 0.0, 50.0, 20.0),
                    region("b", 50.0 + gap, 0.0, 100.0 + gap, 20.0),
                ],
                1.0,
                600,
                50,
            )
        };
        // Justo 3 veces el alto (60 px): sigue siendo una línea; un poco más, dos.
        assert_eq!(texts(&pair(60.0)), ["a b"]);
        assert_eq!(texts(&pair(61.0)), ["a", "b"]);
    }

    #[test]
    fn overlapping_regions_do_not_split_a_row() {
        // La tercera empieza lejos de la segunda, pero la primera (muy ancha) llega hasta ahí.
        let lines = to_lines(
            vec![
                region("ancha", 0.0, 0.0, 400.0, 20.0),
                region("chica", 10.0, 0.0, 40.0, 20.0),
                region("lejos", 410.0, 0.0, 450.0, 20.0),
            ],
            1.0,
            500,
            50,
        );
        assert_eq!(texts(&lines), ["ancha chica lejos"]);
    }

    /// El resultado del banco de pruebas: una captura con un título y un párrafo sale en orden
    /// aunque PaddleOCR entregue las regiones desordenadas.
    #[test]
    fn a_paragraph_reads_in_order_after_the_detector_shuffles_it() {
        let lines = to_lines(
            vec![
                region("land. Many", 100.0, 120.0, 280.0, 150.0),
                region("The natives speak of", 0.0, 80.0, 250.0, 110.0),
                region("The Cursed Arrival", 0.0, 0.0, 250.0, 40.0),
                region("boats coming from a far away", 260.0, 82.0, 600.0, 112.0),
                region("away", 0.0, 120.0, 90.0, 150.0),
            ],
            1.0,
            700,
            200,
        );
        assert_eq!(
            texts(&lines),
            [
                "The Cursed Arrival",
                "The natives speak of boats coming from a far away",
                "away land. Many"
            ]
        );
    }
}
