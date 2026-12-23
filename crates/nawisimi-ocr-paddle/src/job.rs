//! Job Object de Windows con `KILL_ON_JOB_CLOSE`: cuando se cierra su handle (nawisimi termina, o se
//! cae), Windows mata a todos los procesos que estén dentro. Así el motor nunca queda huérfano,
//! ni siquiera si está colgado y no ve que su entrada se cerró.
#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::AsRawHandle;
use std::process::Child;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::core::PCWSTR;

pub struct Job(HANDLE);

// SAFETY: un handle de Job Object se puede usar y cerrar desde cualquier hilo.
unsafe impl Send for Job {}
// SAFETY: ídem; AssignProcessToJobObject es segura entre hilos.
unsafe impl Sync for Job {}

fn to_io(error: windows::core::Error) -> io::Error {
    io::Error::other(error.message())
}

impl Job {
    /// Crea un Job Object anónimo que mata a sus procesos al cerrarse.
    pub fn new() -> io::Result<Self> {
        // SAFETY: sin atributos de seguridad ni nombre; el handle devuelto es nuestro.
        let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(to_io)?;
        let job = Self(handle);
        let info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation:
                windows::Win32::System::JobObjects::JOBOBJECT_BASIC_LIMIT_INFORMATION {
                    LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                    ..Default::default()
                },
            ..Default::default()
        };
        // SAFETY: `info` es una estructura válida del tamaño que se declara y vive durante la
        // llamada; si falla, `job` se cierra al salir.
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .map_err(to_io)?;
        Ok(job)
    }

    /// Mete al proceso hijo en el Job Object. Desde ahí, si el Job Object se cierra, el hijo muere.
    pub fn assign(&self, child: &Child) -> io::Result<()> {
        // SAFETY: `child` mantiene abierto su handle de proceso durante la llamada.
        unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) }.map_err(to_io)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: el handle viene de CreateJobObjectW y solo se cierra aquí, una vez. Al cerrar el
        // último handle, Windows mata a los procesos del Job Object.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use super::*;

    /// Un proceso que dura un minuto si nadie lo mata.
    fn sleeper() -> Child {
        Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn closing_the_job_kills_the_process_inside() {
        let mut child = sleeper();
        let job = Job::new().unwrap();
        job.assign(&child).unwrap();
        assert!(
            child.try_wait().unwrap().is_none(),
            "sigue vivo mientras el Job Object existe"
        );
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            assert!(
                Instant::now() < deadline,
                "el Job Object no mató al proceso"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_process_outside_the_job_is_left_alone() {
        let mut outside = sleeper();
        let mut inside = sleeper();
        let job = Job::new().unwrap();
        job.assign(&inside).unwrap();
        drop(job);
        let _ = inside.wait();
        assert!(outside.try_wait().unwrap().is_none());
        let _ = outside.kill();
        let _ = outside.wait();
    }
}
