//! Reads a payload the way the client's Packet/BitStream classes write it: MSB first.

#[derive(Debug)]
pub struct EndOfPacket;

impl std::fmt::Display for EndOfPacket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("packet ended early")
    }
}

impl std::error::Error for EndOfPacket {}

pub type Result<T> = std::result::Result<T, EndOfPacket>;

#[derive(Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    bit: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, bit: 0 }
    }

    pub fn position(&self) -> usize {
        self.bit
    }

    pub fn remaining(&self) -> usize {
        self.data.len() * 8 - self.bit
    }

    /// Packet.method_6: `n` raw bits (n <= 32).
    pub fn bits(&mut self, n: u32) -> Result<u32> {
        let n = n as usize;
        if n > 32 || self.bit + n > self.data.len() * 8 {
            return Err(EndOfPacket);
        }
        let mut v: u32 = 0;
        for _ in 0..n {
            let byte = self.data[self.bit >> 3];
            v = (v << 1) | ((byte >> (7 - (self.bit & 7))) & 1) as u32;
            self.bit += 1;
        }
        Ok(v)
    }

    /// Packet.method_11: one bit.
    pub fn bool(&mut self) -> Result<bool> {
        Ok(self.bits(1)? == 1)
    }

    /// Packet.method_4: 4-bit size p, then (p + 1) * 2 bits.
    pub fn uint(&mut self) -> Result<u32> {
        let p = self.bits(4)?;
        self.bits((p + 1) * 2)
    }

    /// Packet.method_91: 3-bit size p, then (p + 1) * 2 bits.
    pub fn small_uint(&mut self) -> Result<u32> {
        let p = self.bits(3)?;
        self.bits((p + 1) * 2)
    }

    /// Packet.method_45: sign bit, then uint().
    pub fn sint(&mut self) -> Result<i64> {
        let neg = self.bool()?;
        let v = self.uint()? as i64;
        Ok(if neg { -v } else { v })
    }

    /// Packet.method_13: u16 byte length, then UTF-8.
    pub fn string(&mut self) -> Result<String> {
        let n = self.bits(16)? as usize;
        if n * 8 > self.remaining() {
            return Err(EndOfPacket);
        }
        let mut bytes = Vec::with_capacity(n);
        for _ in 0..n {
            bytes.push(self.bits(8)? as u8);
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Skips `n` raw bits.
    pub fn skip(&mut self, n: usize) -> Result<()> {
        if self.bit + n > self.data.len() * 8 {
            return Err(EndOfPacket);
        }
        self.bit += n;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_msb_first() {
        let mut r = BitReader::new(&[0b1010_0000, 0xFF]);
        assert_eq!(r.bits(1).unwrap(), 1);
        assert_eq!(r.bits(3).unwrap(), 0b010);
        assert_eq!(r.bits(8).unwrap(), 0b0000_1111);
        assert!(r.bits(8).is_err());
    }

    #[test]
    fn reads_variable_uint() {
        // p = 0 -> 2 bits: value 3
        let mut r = BitReader::new(&[0b0000_1100]);
        assert_eq!(r.uint().unwrap(), 3);
    }
}
