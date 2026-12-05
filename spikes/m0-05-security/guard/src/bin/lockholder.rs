//! Test helper: holds the Project Folder lock until killed.
fn main() {
    let mut args = std::env::args().skip(1);
    let lock_dir = std::path::PathBuf::from(args.next().expect("lock dir"));
    let project = std::path::PathBuf::from(args.next().expect("project"));
    match security_guard::lock::ProjectLock::acquire(&lock_dir, &project) {
        Ok(_l) => {
            println!("LOCKED");
            std::thread::sleep(std::time::Duration::from_secs(600));
        }
        Err(e) => {
            println!("NOT-LOCKED {e:?}");
            std::process::exit(2);
        }
    }
}
