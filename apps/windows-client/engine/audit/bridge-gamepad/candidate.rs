#[path = "__PORTABLE_POLICY__"]
mod production;

fn main() {
    let line = std::env::args().nth(1).expect("one command line argument");
    let bytes = line.as_bytes();
    let mut values = [0i32; 7];
    let ok = unsafe {
        production::pl_client_bridge_virtual_gamepad(bytes.as_ptr(), bytes.len(), values.as_mut_ptr())
    } == 1;
    if ok {
        println!("{},{},{},{},{},{},{}", values[0], values[1], values[2], values[3], values[4], values[5], values[6]);
    } else {
        println!("reject");
    }
}
