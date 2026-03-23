use thread_safe_lru_cache::ThreadSafeLruCache;

fn main() {
    let cache = ThreadSafeLruCache::new(3);
    cache.put("a", 1);
    cache.put("b", 2);
    cache.put("c", 3);

    println!("get(a) = {:?}", cache.get(&"a"));
    println!("get(b) = {:?}", cache.get(&"b"));

    // This evicts "c" since "a" and "b" were just accessed.
    cache.put("d", 4);
    println!("get(c) = {:?} (evicted)", cache.get(&"c"));
    println!("get(d) = {:?}", cache.get(&"d"));
    println!("len = {}", cache.len());
}
