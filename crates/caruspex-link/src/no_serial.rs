//! iOS: apps get no serial ports there, and the serialport crate would pull
//! in IOKit, which the App Store does not allow. The small part of its
//! interface that serial.rs uses, so nothing else has to know: no port is
//! ever listed and opening one fails with a clear text.

use std::io::{Read, Write};
use std::time::Duration;

use caruspex_i18n::l;

pub(crate) enum ErrorKind {
    Io(std::io::ErrorKind),
}

pub(crate) struct Error {
    pub kind: ErrorKind,
    pub description: String,
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy)]
pub(crate) enum ClearBuffer {
    Input,
    All,
}
pub(crate) enum DataBits {
    Eight,
}
pub(crate) enum FlowControl {
    None,
}
pub(crate) enum Parity {
    None,
    Even,
}
pub(crate) enum StopBits {
    One,
}

pub(crate) trait SerialPort: Read + Write + Send {
    fn set_timeout(&mut self, timeout: Duration) -> Result<()>;
    fn set_baud_rate(&mut self, baud: u32) -> Result<()>;
    fn set_parity(&mut self, parity: Parity) -> Result<()>;
    fn write_request_to_send(&mut self, level: bool) -> Result<()>;
    fn write_data_terminal_ready(&mut self, level: bool) -> Result<()>;
    fn bytes_to_read(&self) -> Result<u32>;
    fn clear(&self, buffer: ClearBuffer) -> Result<()>;
    fn set_break(&self) -> Result<()>;
    fn clear_break(&self) -> Result<()>;
}

pub(crate) struct Builder;

pub(crate) fn new(_device: &str, _baud: u32) -> Builder {
    Builder
}

impl Builder {
    pub(crate) fn data_bits(self, _: DataBits) -> Self {
        self
    }
    pub(crate) fn parity(self, _: Parity) -> Self {
        self
    }
    pub(crate) fn stop_bits(self, _: StopBits) -> Self {
        self
    }
    pub(crate) fn flow_control(self, _: FlowControl) -> Self {
        self
    }
    pub(crate) fn dtr_on_open(self, _: bool) -> Self {
        self
    }
    pub(crate) fn timeout(self, _: Duration) -> Self {
        self
    }
    pub(crate) fn open(self) -> Result<Box<dyn SerialPort>> {
        Err(Error {
            kind: ErrorKind::Io(std::io::ErrorKind::Unsupported),
            description: l(
                "iPhone und iPad geben Apps keinen Zugriff auf serielle Anschlüsse",
                "iPhone and iPad give apps no access to serial ports",
            )
            .to_string(),
        })
    }
}
