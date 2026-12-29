use std::collections::HashMap;
use std::slice;
use std::time::Instant;

use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_PROP_VIRTUAL, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL,
    MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

struct IfTable(*mut MIB_IF_TABLE2);

impl Drop for IfTable {
    fn drop(&mut self) {
        unsafe { FreeMibTable(self.0.cast()) };
    }
}

impl IfTable {
    fn read() -> Option<Self> {
        let mut table = std::ptr::null_mut();
        let status = unsafe { GetIfTable2(&mut table) };
        (status.0 == 0 && !table.is_null()).then_some(Self(table))
    }

    fn rows(&self) -> &[MIB_IF_ROW2] {
        unsafe {
            slice::from_raw_parts(
                (&raw const (*self.0).Table).cast(),
                (*self.0).NumEntries as usize,
            )
        }
    }
}

#[derive(Default)]
pub struct Network {
    previous: HashMap<u64, (u64, u64)>,
    scratch: HashMap<u64, (u64, u64)>,
    description: String,
    last_sample: Option<Instant>,
}

impl Network {
    pub fn sample(&mut self, now: Instant) -> Option<(u64, u64)> {
        let table = IfTable::read()?;
        let mut received = 0u64;
        let mut sent = 0u64;
        self.scratch.clear();
        for row in table.rows() {
            if !is_physical(row, &mut self.description) {
                continue;
            }
            let luid = unsafe { row.InterfaceLuid.Value };
            let counters = (row.InOctets, row.OutOctets);
            self.scratch.insert(luid, counters);
            if let Some(&(old_in, old_out)) = self.previous.get(&luid) {
                if counters.0 >= old_in && counters.1 >= old_out {
                    received = received.saturating_add(counters.0 - old_in);
                    sent = sent.saturating_add(counters.1 - old_out);
                }
            }
        }
        std::mem::swap(&mut self.previous, &mut self.scratch);
        let elapsed = self
            .last_sample
            .replace(now)
            .map_or(0.0, |previous| (now - previous).as_secs_f64());
        Some(if elapsed > 0.0 {
            (
                (received as f64 / elapsed).round() as u64,
                (sent as f64 / elapsed).round() as u64,
            )
        } else {
            (0, 0)
        })
    }
}

const HARDWARE_INTERFACE: u8 = 1 << 0;
const FILTER_INTERFACE: u8 = 1 << 1;

fn is_physical(row: &MIB_IF_ROW2, description: &mut String) -> bool {
    let flags = row.InterfaceAndOperStatusFlags._bitfield;
    if row.OperStatus != IfOperStatusUp
        || matches!(
            row.Type,
            IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_PROP_VIRTUAL | IF_TYPE_TUNNEL
        )
        || flags & HARDWARE_INTERFACE == 0
        || flags & FILTER_INTERFACE != 0
    {
        return false;
    }

    let end = row
        .Description
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(row.Description.len());
    description.clear();
    description.extend(
        char::decode_utf16(row.Description[..end].iter().copied()).map(|ch| {
            ch.unwrap_or(char::REPLACEMENT_CHARACTER)
                .to_ascii_lowercase()
        }),
    );
    ![
        "hyper-v", "virtual", "vmware", "wintun", "loopback", "npcap",
    ]
    .iter()
    .any(|term| description.contains(term))
        && !description
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|word| matches!(word, "tap" | "miniport" | "filter" | "qos"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::NetworkManagement::IpHelper::{IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211};
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusDown;

    fn is_physical(row: &MIB_IF_ROW2) -> bool {
        super::is_physical(row, &mut String::new())
    }

    fn adapter(interface_type: u32, flags: u8, description: &str) -> MIB_IF_ROW2 {
        let mut row = MIB_IF_ROW2 {
            Type: interface_type,
            OperStatus: IfOperStatusUp,
            ..Default::default()
        };
        row.InterfaceAndOperStatusFlags._bitfield = flags;
        for (slot, character) in row.Description.iter_mut().zip(description.encode_utf16()) {
            *slot = character;
        }
        row
    }

    #[test]
    fn keeps_active_ethernet_and_wifi_hardware() {
        assert!(is_physical(&adapter(
            IF_TYPE_ETHERNET_CSMACD,
            HARDWARE_INTERFACE,
            "Realtek PCIe GbE Family Controller"
        )));
        assert!(is_physical(&adapter(
            IF_TYPE_IEEE80211,
            HARDWARE_INTERFACE,
            "Realtek 8852BE WiFi 6 PCI-E NIC"
        )));
    }

    #[test]
    fn rejects_excluded_types_flags_and_disconnected_adapters() {
        for interface_type in [
            IF_TYPE_SOFTWARE_LOOPBACK,
            IF_TYPE_PROP_VIRTUAL,
            IF_TYPE_TUNNEL,
        ] {
            assert!(!is_physical(&adapter(
                interface_type,
                HARDWARE_INTERFACE,
                "Ethernet Adapter"
            )));
        }
        for flags in [0, FILTER_INTERFACE, HARDWARE_INTERFACE | FILTER_INTERFACE] {
            assert!(!is_physical(&adapter(
                IF_TYPE_ETHERNET_CSMACD,
                flags,
                "Ethernet Adapter"
            )));
        }
        let mut disconnected = adapter(
            IF_TYPE_ETHERNET_CSMACD,
            HARDWARE_INTERFACE,
            "Ethernet Adapter",
        );
        disconnected.OperStatus = IfOperStatusDown;
        assert!(!is_physical(&disconnected));
    }

    #[test]
    fn rejects_virtual_descriptions_even_when_marked_as_hardware() {
        for description in [
            "Hyper-V Ethernet Adapter",
            "Virtual Ethernet Adapter",
            "VMware Network Adapter",
            "TAP-Windows Adapter V9",
            "WINTUN Userspace Tunnel",
            "Microsoft KM-TEST Loopback Adapter",
            "WAN Miniport",
            "Npcap Packet Driver",
            "Packet FILTER",
            "QoS Packet Scheduler",
        ] {
            assert!(
                !is_physical(&adapter(
                    IF_TYPE_ETHERNET_CSMACD,
                    HARDWARE_INTERFACE,
                    description
                )),
                "{description}"
            );
        }
    }
}
