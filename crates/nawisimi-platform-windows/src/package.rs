//! Identidad de paquete: distingue la edición de Microsoft Store, instalada como MSIX, del resto
//! (decisión 0015).

#![allow(unsafe_code)]

use std::sync::LazyLock;

use windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE;
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;

/// ¿El proceso corre desde un paquete MSIX? No cambia mientras el proceso vive.
pub fn is_packaged() -> bool {
    static PACKAGED: LazyLock<bool> = LazyLock::new(|| {
        let mut length = 0;
        // SAFETY: con largo 0 y sin búfer, la función solo escribe el largo necesario en `length`.
        let result = unsafe { GetCurrentPackageFullName(&raw mut length, None) };
        // Con paquete responde «búfer insuficiente»: el nombre no hace falta.
        result != APPMODEL_ERROR_NO_PACKAGE
    });
    *PACKAGED
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tests_do_not_run_from_a_package() {
        assert!(!is_packaged());
    }
}
