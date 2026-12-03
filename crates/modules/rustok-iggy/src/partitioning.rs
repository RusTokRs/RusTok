pub use rustok_iggy_connector::tenant_partition_index;

use uuid::Uuid;

pub fn partition_key(tenant_id: Uuid) -> String {
    tenant_id.to_string()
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
    fn tenant_partition_index_is_deterministic() {
        let key = "tenant-123";
        let p1 = tenant_partition_index(key, 8);
        let p2 = tenant_partition_index(key, 8);

        assert_eq!(p1, p2);
        assert_eq!(p1, Some(5));
    }

    #[test]
    fn tenant_partition_index_distributes_keys() {
        let mut partitions = std::collections::HashSet::new();

        for i in 0..100 {
            let key = format!("tenant-{}", i);
            let partition = tenant_partition_index(&key, 8).unwrap();
            assert!(partition < 8, "Partition {} out of range", partition);
            partitions.insert(partition);
        }

        assert!(partitions.len() > 1, "All keys mapped to same partition");
    }

    #[test]
    fn tenant_partition_index_respects_partition_count() {
        for i in 0..1000 {
            let key = format!("key-{}", i);
            let partition = tenant_partition_index(&key, 16).unwrap();
            assert!(
                partition < 16,
                "Partition {} out of range for 16 partitions",
                partition
            );
        }
    }

    #[test]
    fn tenant_partition_index_rejects_zero_partitions() {
        assert_eq!(tenant_partition_index("test-key", 0), None);
    }
}
