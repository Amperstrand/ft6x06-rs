//! The drivers against a bus with one device on it.
//!
//! Every accessor is checked for three things: that it asks for its own register, that it asks at the
//! address it was given, and that it gives back what the device answered. The answers are the ones an
//! FT6X06 on an STM32F469I-DISCO gave through this crate on 2026-12-21: chip ID `0x11`, firmware ID
//! `0x13`, and `0` touch points with nothing on the panel.
#![cfg(any(feature = "sync-driver", feature = "async-driver"))]

// The items below are the same whichever crate names them: embedded-hal-async re-exports embedded-hal's.
#[cfg(feature = "sync-driver")]
use embedded_hal as hal;
#[cfg(all(not(feature = "sync-driver"), feature = "async-driver"))]
use embedded_hal_async as hal;

#[cfg(feature = "sync-driver")]
use hal::i2c::I2c;

use hal::i2c::{ErrorKind, ErrorType, NoAcknowledgeSource, Operation, SevenBitAddress};

/// One FT6x06 on the bus.
///
/// It remembers every transaction as (address, the bytes written, how many bytes were read), answers
/// each register from `registers` and the ones after it, as the chip does, and refuses everything at
/// any other address: nothing answers there.
#[derive(Debug, Default)]
struct OneDevice {
    device_at: u8,
    registers: [(u8, u8); 16],
    log: Vec<(u8, Vec<u8>, usize)>,
}

impl OneDevice {
    /// At `0x38`, answering what the board's chip answered, with no finger on the panel.
    fn on_the_board() -> Self {
        Self {
            device_at: 0x38,
            registers: [
                (0x02, 0x00),
                (0x86, 0x01),
                (0x87, 30),
                (0x88, 10),
                (0x89, 25),
                (0xA3, 0x64),
                (0xA4, 0x01),
                (0xA6, 0x13),
                (0xA8, 0x11),
                (0x00, 0x00),
                (0x00, 0x00),
                (0x00, 0x00),
                (0x00, 0x00),
                (0x00, 0x00),
                (0x00, 0x00),
                (0x00, 0x00),
            ],
            log: Vec::new(),
        }
    }

    fn answering(mut self, register: u8, value: u8) -> Self {
        self.set(register, value);
        self
    }

    /// A device somewhere else than the default address.
    fn at(mut self, address: u8) -> Self {
        self.device_at = address;
        self
    }

    /// Nothing on the bus at all.
    fn nowhere() -> Self {
        Self::default()
    }

    /// A value for a register the device did not have yet takes a free slot.
    fn set(&mut self, register: u8, value: u8) {
        if let Some(slot) = self.registers.iter_mut().find(|(reg, _)| *reg == register) {
            slot.1 = value;
        } else if let Some(slot) = self.registers.iter_mut().find(|(reg, _)| *reg == 0) {
            *slot = (register, value);
        }
    }

    fn get(&self, register: u8) -> u8 {
        self.registers
            .iter()
            .find(|(reg, _)| *reg == register)
            .map_or(0, |(_, value)| *value)
    }

    fn serve(&mut self, address: u8, operations: &mut [Operation<'_>]) -> Result<(), ErrorKind> {
        let mut written = Vec::new();
        if address != self.device_at {
            self.log.push((address, written, 0));
            return Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address));
        }
        let mut register = 0u8;
        let mut read = 0;
        for operation in operations {
            match operation {
                Operation::Read(buffer) => {
                    for slot in buffer.iter_mut() {
                        *slot = self.get(register);
                        register = register.wrapping_add(1);
                        read += 1;
                    }
                }
                Operation::Write(bytes) => {
                    for &byte in bytes.iter() {
                        if written.is_empty() {
                            register = byte; // the first byte names the register
                        } else {
                            self.set(register, byte); // the rest are values, written there and upward
                            register = register.wrapping_add(1);
                        }
                        written.push(byte);
                    }
                }
            }
        }
        self.log.push((address, written, read));
        Ok(())
    }
}

impl ErrorType for OneDevice {
    type Error = ErrorKind;
}

/// The sync bus. (The async one is implemented in `async_bus`, when that driver is built.)
#[cfg(feature = "sync-driver")]
impl I2c<SevenBitAddress> for OneDevice {
    fn transaction(
        &mut self,
        address: u8,
        operations: &mut [Operation<'_>],
    ) -> Result<(), ErrorKind> {
        self.serve(address, operations)
    }
}

#[cfg(feature = "async-driver")]
mod async_bus {
    use super::*;

    impl embedded_hal_async::i2c::I2c<SevenBitAddress> for OneDevice {
        async fn transaction(
            &mut self,
            address: u8,
            operations: &mut [Operation<'_>],
        ) -> Result<(), ErrorKind> {
            self.serve(address, operations)
        }
    }

    /// Runs a future that never waits: the bus answers at once, so a waker that does nothing is enough.
    pub(super) fn block_on<F: core::future::Future>(future: F) -> F::Output {
        use core::pin::pin;
        use core::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
        static NOOP: RawWakerVTable =
            RawWakerVTable::new(|p| RawWaker::new(p, &NOOP), |_| {}, |_| {}, |_| {});
        // SAFETY: the waker's functions do nothing. A future that waited forever would hang here,
        // which would be the test's failure, not undefined behaviour.
        let waker = unsafe { Waker::from_raw(RawWaker::new(core::ptr::null(), &NOOP)) };
        let mut context = Context::from_waker(&waker);
        let mut future = pin!(future);
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
                return output;
            }
        }
    }
}

#[cfg(feature = "sync-driver")]
mod sync_driver {
    use super::{ErrorKind, OneDevice};
    use ft6x06_rs::{ControlMode, DriverError, FT6x06, InterruptMode};

    #[test]
    fn chip_id_is_register_0xa8_as_the_device_answered() {
        let mut dev = FT6x06::new(OneDevice::on_the_board());
        assert_eq!(dev.chip_id().unwrap(), 0x11);
        assert_eq!(dev.destroy().log, vec![(0x38, vec![0xA8], 1)]);
    }

    #[test]
    fn firmware_id_is_register_0xa6_as_the_device_answered() {
        let mut dev = FT6x06::new(OneDevice::on_the_board());
        assert_eq!(dev.firmware_id().unwrap(), 0x13);
        assert_eq!(dev.destroy().log, vec![(0x38, vec![0xA6], 1)]);
    }

    #[test]
    fn td_status_is_the_low_nibble_of_register_0x02() {
        for (register, expected) in [
            (0x00, 0x00),
            (0x01, 0x01),
            (0x12, 0x02),
            (0xF2, 0x02),
            (0x2F, 0x0F),
        ] {
            let mut dev = FT6x06::new(OneDevice::on_the_board().answering(0x02, register));
            assert_eq!(
                dev.td_status().unwrap(),
                expected,
                "TD_STATUS = {register:#04x}"
            );
            assert_eq!(dev.destroy().log, vec![(0x38, vec![0x02], 1)]);
        }
    }

    #[test]
    fn by_default_the_device_is_spoken_to_at_0x38() {
        let mut dev = FT6x06::new(OneDevice::on_the_board());
        assert_eq!(dev.get_control_mode().unwrap(), ControlMode::MonitorIdle);
        assert_eq!(dev.get_report_rates().unwrap(), (10, 25));
        assert_eq!(dev.get_interrupt_mode().unwrap(), InterruptMode::Trigger);
        assert_eq!(dev.get_touch_event().unwrap(), None);
        assert_eq!(
            dev.destroy().log,
            vec![
                (0x38, vec![0x86], 1),
                (0x38, vec![0x88], 2),
                (0x38, vec![0xA4], 1),
                (0x38, vec![0x01], 14)
            ]
        );
    }

    #[test]
    fn a_device_elsewhere_is_reached_through_new_with_addr() {
        let mut dev = FT6x06::new_with_addr(OneDevice::on_the_board().at(0x2A), 0x2A);
        assert_eq!(dev.chip_id().unwrap(), 0x11);
        assert_eq!(dev.firmware_id().unwrap(), 0x13);
        assert_eq!(
            dev.destroy().log,
            vec![(0x2A, vec![0xA8], 1), (0x2A, vec![0xA6], 1)]
        );
    }

    #[test]
    fn and_the_default_constructor_does_not_reach_it_there() {
        let mut dev = FT6x06::new(OneDevice::on_the_board().at(0x2A));
        assert!(matches!(dev.chip_id(), Err(DriverError::I2cError(_))));
        assert_eq!(dev.destroy().log, vec![(0x38, vec![], 0)]);
    }

    #[test]
    fn a_refused_read_comes_back_as_the_bus_error() {
        let mut dev = FT6x06::new(OneDevice::nowhere());
        assert!(matches!(
            dev.chip_id(),
            Err(DriverError::I2cError(ErrorKind::NoAcknowledge(_)))
        ));
        assert!(matches!(dev.firmware_id(), Err(DriverError::I2cError(_))));
        assert!(matches!(dev.td_status(), Err(DriverError::I2cError(_))));
        assert_eq!(dev.destroy().log.len(), 3);
    }

    #[test]
    fn the_setters_write_the_register_then_its_value() {
        let mut dev = FT6x06::new(OneDevice::on_the_board());
        dev.set_control_mode(ControlMode::ForceActive).unwrap();
        dev.set_active_idle_timeout(0x1E).unwrap();
        dev.set_report_rates(60, 25).unwrap();
        dev.set_interrupt_mode(InterruptMode::Poll).unwrap();
        assert_eq!(
            dev.destroy().log,
            vec![
                (0x38, vec![0x86, 0x00], 0),
                (0x38, vec![0x87, 30], 0),
                (0x38, vec![0x88, 60, 25], 0),
                (0x38, vec![0xA4, 0x00], 0),
            ]
        );
    }

    #[test]
    fn what_is_written_can_be_read_back() {
        let mut dev = FT6x06::new(OneDevice::on_the_board());
        dev.set_control_mode(ControlMode::ForceActive).unwrap();
        dev.set_report_rates(60, 40).unwrap();
        assert_eq!(dev.get_control_mode().unwrap(), ControlMode::ForceActive);
        assert_eq!(dev.get_report_rates().unwrap(), (60, 40));
    }

    #[test]
    fn a_value_that_is_no_mode_is_an_invalid_response() {
        let mut dev = FT6x06::new(OneDevice::on_the_board().answering(0x86, 0x07));
        assert!(matches!(
            dev.get_control_mode(),
            Err(DriverError::InvalidResponse)
        ));
        let mut dev = FT6x06::new(OneDevice::on_the_board().answering(0xA4, 0xFF));
        assert!(matches!(
            dev.get_interrupt_mode(),
            Err(DriverError::InvalidResponse)
        ));
    }

    #[test]
    fn the_touch_event_is_fourteen_bytes_from_0x01() {
        let mut dev = FT6x06::new(OneDevice::on_the_board().answering(0x02, 0x00));
        assert_eq!(dev.get_touch_event().unwrap(), None);
        assert_eq!(dev.destroy().log, vec![(0x38, vec![0x01], 14)]);

        // One finger at (100, 50): TD_STATUS 1, XH 0x00 XL 0x64, YH 0x00 YL 0x32.
        let bus = OneDevice::on_the_board()
            .answering(0x02, 0x01)
            .answering(0x03, 0x00)
            .answering(0x04, 0x64)
            .answering(0x05, 0x00)
            .answering(0x06, 0x32);
        let mut dev = FT6x06::new(bus);
        let event = dev.get_touch_event().unwrap().expect("one touch point");
        assert_eq!((event.primary_point.x, event.primary_point.y), (100, 50));
        assert!(event.secondary_point.is_none());

        // Two: the second point's registers are there too.
        let bus = OneDevice::on_the_board().answering(0x02, 0x02);
        let mut dev = FT6x06::new(bus);
        assert!(dev
            .get_touch_event()
            .unwrap()
            .unwrap()
            .secondary_point
            .is_some());

        // Three is not a number of fingers the chip reports: no event.
        let bus = OneDevice::on_the_board().answering(0x02, 0x03);
        let mut dev = FT6x06::new(bus);
        assert_eq!(dev.get_touch_event().unwrap(), None);
    }
}

#[cfg(feature = "async-driver")]
mod async_driver {
    use super::{async_bus::block_on, OneDevice};
    use ft6x06_rs::{DriverError, FT6x06Async};

    #[test]
    fn chip_id_is_register_0xa8_as_the_device_answered() {
        let mut dev = FT6x06Async::new(OneDevice::on_the_board());
        assert_eq!(block_on(dev.chip_id()).unwrap(), 0x11);
        assert_eq!(dev.destroy().log, vec![(0x38, vec![0xA8], 1)]);
    }

    #[test]
    fn firmware_id_is_register_0xa6_as_the_device_answered() {
        let mut dev = FT6x06Async::new(OneDevice::on_the_board());
        assert_eq!(block_on(dev.firmware_id()).unwrap(), 0x13);
        assert_eq!(dev.destroy().log, vec![(0x38, vec![0xA6], 1)]);
    }

    #[test]
    fn td_status_is_the_low_nibble_of_register_0x02() {
        let mut dev = FT6x06Async::new(OneDevice::on_the_board().answering(0x02, 0xF2));
        assert_eq!(block_on(dev.td_status()).unwrap(), 0x02);
        assert_eq!(dev.destroy().log, vec![(0x38, vec![0x02], 1)]);
    }

    #[test]
    fn a_device_elsewhere_is_reached_through_new_with_addr() {
        let mut dev = FT6x06Async::new_with_addr(OneDevice::on_the_board().at(0x2A), 0x2A);
        assert_eq!(block_on(dev.chip_id()).unwrap(), 0x11);
        assert_eq!(block_on(dev.firmware_id()).unwrap(), 0x13);
        assert_eq!(
            dev.destroy().log,
            vec![(0x2A, vec![0xA8], 1), (0x2A, vec![0xA6], 1)]
        );
    }

    #[test]
    fn and_the_default_constructor_does_not_reach_it_there() {
        let mut dev = FT6x06Async::new(OneDevice::on_the_board().at(0x2A));
        assert!(matches!(
            block_on(dev.chip_id()),
            Err(DriverError::I2cError(_))
        ));
        assert_eq!(dev.destroy().log, vec![(0x38, vec![], 0)]);
    }

    #[test]
    fn a_refused_read_comes_back_as_the_bus_error() {
        let mut dev = FT6x06Async::new(OneDevice::nowhere());
        assert!(matches!(
            block_on(dev.chip_id()),
            Err(DriverError::I2cError(_))
        ));
        assert!(matches!(
            block_on(dev.firmware_id()),
            Err(DriverError::I2cError(_))
        ));
        assert!(matches!(
            block_on(dev.td_status()),
            Err(DriverError::I2cError(_))
        ));
        assert_eq!(dev.destroy().log.len(), 3);
    }
}
