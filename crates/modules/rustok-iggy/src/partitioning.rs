pub use rustok_iggy_connector::{tenant_partition_index, TENANT_PARTITION_ROUTING_VERSION};

use uuid::Uuid;

pub fn partition_key(tenant_id: Uuid) -> String {
    tenant_id.to_string()
}

/// Compatibility projection. The old public helper returns zero for a
/// zero partition count; actual publication must use tenant_partition_index
/// and reject None rather than treating it as partition zero.
pub fn calculate_partition(key: &str, num_partitions: u32) -> u32 {
    tenant_partition_index(key, num_partitions).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_key_produces_consistent_format() {
        let tenant_id = Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap();
        let key = partition_key(tenant_id);

        assert_eq!(key, "550e8400-e29b-41d4-a716-446655440000");
    }

    #[test]
    fn calculate_partition_is_deterministic() {
        let key = "tenant-123";
        let p1 = calculate_partition(key, 8);
        let p2 = calculate_partition(key, 8);

        assert_eq!(p1, p2);
        assert_eq!(p1, 5);
        assert_eq!(tenant_partition_index(key, 8), Some(p1));
    }

    #[test]
    fn calculate_partition_distributes_keys() {
        let mut partitions = std::collections::HashSet::new();

        for i in 0..100 {
            let key = format!("tenant-{}", i);
            let partition = calculate_partition(&key, 8);
            assert!(partition < 8, "Partition {} out of range", partition);
            partitions.insert(partition);
        }

        assert!(partitions.len() > 1, "All keys mapped to same partition");
    }

    #[test]
    fn calculate_partition_respects_partition_count() {
        for i in 0..1000 {
            let key = format!("key-{}", i);
            let partition = calculate_partition(&key, 16);
            assert!(
                partition < 16,
                "Partition {} out of range for 16 partitions",
                partition
            );
        }
    }

    #[test]
    fn calculate_partition_handles_zero_partitions() {
        assert_eq!(calculate_partition("test-key", 0), 0);
    }
}
