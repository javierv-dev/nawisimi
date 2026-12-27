//! Íconos que muestra el Explorador. Windows guarda en caché el ícono de cada ejecutable por su
//! ruta; al actualizar, la ruta no cambia y los accesos directos seguirían con el ícono viejo.

#![allow(unsafe_code)]

use windows::Win32::UI::Shell::{
    SHCNE_ASSOCCHANGED, SHCNF_FLUSHNOWAIT, SHCNF_IDLIST, SHChangeNotify,
};

/// Pide al Explorador que vuelva a leer los íconos del escritorio, el menú Inicio y las carpetas.
/// No espera la respuesta ni informa errores: Windows no los devuelve.
pub fn refresh() {
    // SAFETY: este aviso no lleva datos; los dos punteros deben ser nulos.
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED,
            SHCNF_IDLIST | SHCNF_FLUSHNOWAIT,
            None,
            None,
        );
    }
}
