mod client_control_cipher;
mod media_crypto;

use client_control_cipher::{pl_client_control_open, pl_client_control_seal};
use std::{env, fmt::Write};

fn main() {
    let a: Vec<_> = env::args().collect();
    let modern = a[2] == "1";
    let mut sequence: u64 = a[3].parse().unwrap();
    let kind: u16 = a[4].parse().unwrap();
    let mut input: Vec<_> = a[5]
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    let key = [0x65; 16];
    let mut output = vec![0; input.len() + 28];
    let clear = match a[1].as_str() {
        "seal" => {
            output[28..].copy_from_slice(&input);
            unsafe {
                pl_client_control_seal(
                    &key,
                    modern,
                    &mut sequence,
                    kind,
                    output.as_mut_ptr(),
                    output.len(),
                )
            }
            .then_some(&output[..])
        }
        "open" => {
            let len =
                unsafe { pl_client_control_open(&key, modern, input.as_mut_ptr(), input.len()) };
            if len == 0 {
                None
            } else {
                Some(&input[26..26 + len])
            }
        }
        "audio" => {
            let mut iv = [0; 16];
            iv[..4].copy_from_slice(
                &(sequence as u32)
                    .wrapping_add(u32::from(kind))
                    .to_be_bytes(),
            );
            let len = unsafe {
                media_crypto::pl_opus_crypt(
                    key.as_ptr(),
                    key.len(),
                    iv.as_ptr(),
                    false,
                    input.as_ptr(),
                    input.len(),
                    output.as_mut_ptr(),
                    output.len(),
                )
            };
            if len < 0 {
                None
            } else {
                Some(&output[..len as usize])
            }
        }
        _ => panic!("Unknown replay operation"),
    };
    if let Some(bytes) = clear {
        let mut text = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            write!(&mut text, "{byte:02x}").unwrap();
        }
        println!("{text}");
    } else {
        println!("reject");
    }
}
