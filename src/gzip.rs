use flate2::bufread::GzDecoder;
use std::io::{self, Read};

pub(crate) struct Gzip<'a>(GzDecoder<&'a [u8]>);

impl<'a> Gzip<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self(GzDecoder::new(bytes))
    }
}

impl Read for Gzip<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            let count = self.0.read(out)?;
            if count > 0 {
                return Ok(count);
            }
            let rest = *self.0.get_ref();
            if rest.iter().all(|&byte| byte == 0) {
                *self.0.get_mut() = &[];
                return Ok(0);
            }
            self.0.reset(rest);
        }
    }
}
