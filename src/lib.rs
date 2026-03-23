use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex};

/// A node in the doubly-linked list that tracks LRU ordering.
struct Node<K, V> {
    key: K,
    value: V,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Internal LRU cache state (not thread-safe on its own).
struct LruCacheInner<K, V> {
    /// Maps keys to their index in the `nodes` slab.
    map: HashMap<K, usize>,
    /// Slab-allocated doubly-linked list nodes.
    nodes: Vec<Option<Node<K, V>>>,
    /// Stack of free indices for reuse.
    free: Vec<usize>,
    /// Index of the most recently used node (head of the list).
    head: Option<usize>,
    /// Index of the least recently used node (tail of the list).
    tail: Option<usize>,
    /// Maximum number of entries.
    capacity: usize,
}

impl<K: Clone + Eq + Hash, V> LruCacheInner<K, V> {
    fn new(capacity: usize) -> Self {
        assert!(capacity > 0, "capacity must be greater than zero");
        Self {
            map: HashMap::with_capacity(capacity),
            nodes: Vec::with_capacity(capacity),
            free: Vec::new(),
            head: None,
            tail: None,
            capacity,
        }
    }

    /// Allocate a slot in the slab and return its index.
    fn alloc(&mut self, node: Node<K, V>) -> usize {
        if let Some(idx) = self.free.pop() {
            self.nodes[idx] = Some(node);
            idx
        } else {
            let idx = self.nodes.len();
            self.nodes.push(Some(node));
            idx
        }
    }

    /// Detach a node from the linked list (does NOT free the slot).
    fn detach(&mut self, idx: usize) {
        let (prev, next) = {
            let node = self.nodes[idx].as_ref().unwrap();
            (node.prev, node.next)
        };

        match prev {
            Some(p) => self.nodes[p].as_mut().unwrap().next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.nodes[n].as_mut().unwrap().prev = prev,
            None => self.tail = prev,
        }

        let node = self.nodes[idx].as_mut().unwrap();
        node.prev = None;
        node.next = None;
    }

    /// Push a node to the front (most-recently-used position).
    fn push_front(&mut self, idx: usize) {
        let node = self.nodes[idx].as_mut().unwrap();
        node.prev = None;
        node.next = self.head;

        if let Some(old_head) = self.head {
            self.nodes[old_head].as_mut().unwrap().prev = Some(idx);
        }
        self.head = Some(idx);
        if self.tail.is_none() {
            self.tail = Some(idx);
        }
    }

    /// Move an existing node to the front.
    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        self.detach(idx);
        self.push_front(idx);
    }

    /// Evict the least recently used entry and return its key.
    fn evict_lru(&mut self) -> Option<K> {
        let tail_idx = self.tail?;
        self.detach(tail_idx);
        let node = self.nodes[tail_idx].take().unwrap();
        self.free.push(tail_idx);
        self.map.remove(&node.key);
        Some(node.key)
    }

    fn get(&mut self, key: &K) -> Option<&V> {
        let idx = *self.map.get(key)?;
        self.move_to_front(idx);
        Some(&self.nodes[idx].as_ref().unwrap().value)
    }

    fn put(&mut self, key: K, value: V) {
        if let Some(&idx) = self.map.get(&key) {
            // Update existing entry.
            self.nodes[idx].as_mut().unwrap().value = value;
            self.move_to_front(idx);
        } else {
            // Evict if at capacity.
            if self.map.len() >= self.capacity {
                self.evict_lru();
            }
            let node = Node {
                key: key.clone(),
                value,
                prev: None,
                next: None,
            };
            let idx = self.alloc(node);
            self.map.insert(key, idx);
            self.push_front(idx);
        }
    }

    fn len(&self) -> usize {
        self.map.len()
    }
}

// ---------------------------------------------------------------------------
// Public thread-safe wrapper
// ---------------------------------------------------------------------------

/// A thread-safe LRU cache backed by a `Mutex`.
///
/// `ThreadSafeLruCache` can be shared across threads via `Arc` cloning.
/// All operations (`get`, `put`, `len`) acquire the internal lock for the
/// shortest duration necessary, making it safe under concurrent access.
pub struct ThreadSafeLruCache<K, V> {
    inner: Arc<Mutex<LruCacheInner<K, V>>>,
}

impl<K: Clone + Eq + Hash, V: Clone> ThreadSafeLruCache<K, V> {
    /// Create a new cache with the given maximum capacity.
    ///
    /// # Panics
    /// Panics if `capacity` is zero.
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(LruCacheInner::new(capacity))),
        }
    }

    /// Retrieve a value by key, marking it as most recently used.
    ///
    /// Returns `None` if the key is not present.
    pub fn get(&self, key: &K) -> Option<V> {
        let mut cache = self.inner.lock().unwrap();
        cache.get(key).cloned()
    }

    /// Insert or update a key–value pair.
    ///
    /// If the cache is at capacity and the key is new, the least recently
    /// used entry is evicted first.
    pub fn put(&self, key: K, value: V) {
        let mut cache = self.inner.lock().unwrap();
        cache.put(key, value);
    }

    /// Return the number of entries currently in the cache.
    pub fn len(&self) -> usize {
        let cache = self.inner.lock().unwrap();
        cache.len()
    }

    /// Return `true` if the cache contains no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<K: Clone + Eq + Hash, V: Clone> Clone for ThreadSafeLruCache<K, V> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    // -----------------------------------------------------------------------
    // Unit tests — single-threaded correctness
    // -----------------------------------------------------------------------

    #[test]
    fn test_basic_put_and_get() {
        let cache = ThreadSafeLruCache::new(3);
        cache.put("a", 1);
        cache.put("b", 2);
        cache.put("c", 3);

        assert_eq!(cache.get(&"a"), Some(1));
        assert_eq!(cache.get(&"b"), Some(2));
        assert_eq!(cache.get(&"c"), Some(3));
    }

    #[test]
    fn test_get_missing_key() {
        let cache: ThreadSafeLruCache<&str, i32> = ThreadSafeLruCache::new(2);
        assert_eq!(cache.get(&"x"), None);
    }

    #[test]
    fn test_eviction_on_capacity() {
        let cache = ThreadSafeLruCache::new(2);
        cache.put("a", 1);
        cache.put("b", 2);
        // This should evict "a" (least recently used).
        cache.put("c", 3);

        assert_eq!(cache.get(&"a"), None);
        assert_eq!(cache.get(&"b"), Some(2));
        assert_eq!(cache.get(&"c"), Some(3));
    }

    #[test]
    fn test_access_refreshes_lru_order() {
        let cache = ThreadSafeLruCache::new(2);
        cache.put("a", 1);
        cache.put("b", 2);

        // Access "a" so it becomes most recently used.
        assert_eq!(cache.get(&"a"), Some(1));

        // Insert "c" — should evict "b" (now the LRU), not "a".
        cache.put("c", 3);
        assert_eq!(cache.get(&"b"), None);
        assert_eq!(cache.get(&"a"), Some(1));
        assert_eq!(cache.get(&"c"), Some(3));
    }

    #[test]
    fn test_update_existing_key() {
        let cache = ThreadSafeLruCache::new(2);
        cache.put("a", 1);
        cache.put("b", 2);
        // Updating "a" should refresh it and change its value.
        cache.put("a", 10);

        assert_eq!(cache.get(&"a"), Some(10));
        assert_eq!(cache.len(), 2);

        // Inserting "c" should evict "b" because "a" was refreshed.
        cache.put("c", 3);
        assert_eq!(cache.get(&"b"), None);
    }

    #[test]
    fn test_capacity_one() {
        let cache = ThreadSafeLruCache::new(1);
        cache.put("a", 1);
        assert_eq!(cache.get(&"a"), Some(1));

        cache.put("b", 2);
        assert_eq!(cache.get(&"a"), None);
        assert_eq!(cache.get(&"b"), Some(2));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn test_len_and_is_empty() {
        let cache = ThreadSafeLruCache::new(3);
        assert!(cache.is_empty());
        assert_eq!(cache.len(), 0);

        cache.put("a", 1);
        assert_eq!(cache.len(), 1);

        cache.put("b", 2);
        cache.put("c", 3);
        assert_eq!(cache.len(), 3);

        // Adding beyond capacity doesn't increase len.
        cache.put("d", 4);
        assert_eq!(cache.len(), 3);
    }

    #[test]
    fn test_eviction_order_multiple() {
        let cache = ThreadSafeLruCache::new(3);
        cache.put(1, "a");
        cache.put(2, "b");
        cache.put(3, "c");

        // Access order: 1, 2, 3 → LRU is 1
        // Touch 1 → LRU becomes 2
        cache.get(&1);
        cache.put(4, "d"); // evicts 2
        assert_eq!(cache.get(&2), None);
        assert_eq!(cache.get(&1), Some("a"));
        assert_eq!(cache.get(&3), Some("c"));
        assert_eq!(cache.get(&4), Some("d"));
    }

    #[test]
    #[should_panic(expected = "capacity must be greater than zero")]
    fn test_zero_capacity_panics() {
        let _cache: ThreadSafeLruCache<i32, i32> = ThreadSafeLruCache::new(0);
    }

    // -----------------------------------------------------------------------
    // Concurrency tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_concurrent_puts() {
        let cache = ThreadSafeLruCache::new(100);
        let mut handles = vec![];

        for t in 0..10 {
            let c = cache.clone();
            handles.push(thread::spawn(move || {
                for i in 0..100 {
                    c.put(t * 100 + i, i);
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        // The cache should contain at most 100 entries.
        assert!(cache.len() <= 100);
    }

    #[test]
    fn test_concurrent_gets_and_puts() {
        let cache = ThreadSafeLruCache::new(50);
        // Pre-populate.
        for i in 0..50 {
            cache.put(i, i * 10);
        }

        let mut handles = vec![];

        // Spawn readers.
        for _ in 0..5 {
            let c = cache.clone();
            handles.push(thread::spawn(move || {
                for i in 0..50 {
                    let _ = c.get(&i);
                }
            }));
        }

        // Spawn writers.
        for t in 0..5 {
            let c = cache.clone();
            handles.push(thread::spawn(move || {
                for i in 0..50 {
                    c.put(1000 + t * 50 + i, i);
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        assert!(cache.len() <= 50);
    }

    #[test]
    fn test_concurrent_same_keys() {
        // Multiple threads writing to the same key should not corrupt state.
        let cache = ThreadSafeLruCache::new(10);
        let mut handles = vec![];

        for t in 0..10 {
            let c = cache.clone();
            handles.push(thread::spawn(move || {
                for _ in 0..1000 {
                    c.put("shared", t);
                    let _ = c.get(&"shared");
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        // "shared" must still be present and hold a valid value (0..10).
        let val = cache.get(&"shared").expect("shared key must exist");
        assert!((0..10).contains(&val));
        assert!(cache.len() <= 10);
    }

    #[test]
    fn test_no_deadlock_under_contention() {
        // High contention: many threads doing rapid gets and puts.
        let cache = ThreadSafeLruCache::new(16);
        let mut handles = vec![];

        for t in 0..20 {
            let c = cache.clone();
            handles.push(thread::spawn(move || {
                for i in 0..5000 {
                    if i % 2 == 0 {
                        c.put(t * 1000 + i, i);
                    } else {
                        let _ = c.get(&(t * 1000 + i - 1));
                    }
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        assert!(cache.len() <= 16);
    }

    #[test]
    fn test_eviction_under_concurrency() {
        // Ensure that after heavy concurrent writes, the cache never exceeds capacity.
        let capacity = 32;
        let cache = ThreadSafeLruCache::new(capacity);
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let mut handles = vec![];

        for t in 0..8 {
            let c = cache.clone();
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                b.wait(); // Synchronize all threads to maximize contention.
                for i in 0..500 {
                    c.put(t * 500 + i, i);
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        assert_eq!(cache.len(), capacity);
    }

    #[test]
    fn test_clone_shares_state() {
        let cache = ThreadSafeLruCache::new(10);
        let clone = cache.clone();

        cache.put("x", 42);
        assert_eq!(clone.get(&"x"), Some(42));

        clone.put("y", 99);
        assert_eq!(cache.get(&"y"), Some(99));
    }
}
