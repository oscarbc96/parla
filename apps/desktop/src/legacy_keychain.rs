//! Deleting a keychain item that another build of the app stored (macOS).
//!
//! The keychain ties an item to the code that stored it. Without an Apple team
//! ID that is one build, so after an update `SecItemDelete` (what GPUI uses) is
//! refused. `SecKeychainItemDelete` on a reference is not, and neither step
//! reads the secret or shows a prompt.

use std::ptr;

use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_security::{
    SecItemCopyMatching, SecKeychainItem, errSecInternalComponent, errSecItemNotFound,
    errSecSuccess, kSecAttrServer, kSecClass, kSecClassInternetPassword, kSecReturnRef,
};

/// Deletes the internet password whose server is `url`. A missing item is
/// `Ok`. The error is the keychain's status code.
pub fn delete_item(url: &str) -> Result<(), i32> {
    let server = CFString::from_str(url);
    let mut found: *const CFType = ptr::null();
    // SAFETY: the keys are Security's own constants with values of the types
    // they document, and `found` outlives the call.
    let status = unsafe {
        let query = CFDictionary::<CFString, CFType>::from_slices(
            &[kSecClass, kSecAttrServer, kSecReturnRef],
            &[
                kSecClassInternetPassword.as_ref(),
                server.as_ref(),
                CFBoolean::new(true).as_ref(),
            ],
        );
        SecItemCopyMatching(query.as_opaque(), &mut found)
    };
    if status == errSecItemNotFound {
        return Ok(());
    }
    if status != errSecSuccess {
        return Err(status);
    }
    let found = ptr::NonNull::new(found.cast_mut()).ok_or(errSecInternalComponent)?;
    // SAFETY: a successful copy hands over one retain of a valid object.
    let found = unsafe { CFRetained::from_raw(found) };
    let item = found
        .downcast::<SecKeychainItem>()
        .map_err(|_| errSecInternalComponent)?;
    // SAFETY: `item` is a valid keychain item reference.
    #[allow(deprecated)] // No replacement deletes another build's item.
    let status = unsafe { item.delete() };
    if status == errSecSuccess {
        Ok(())
    } else {
        Err(status)
    }
}

#[cfg(test)]
mod tests {
    /// Only looks the name up: nothing by this name is ever stored.
    #[test]
    fn a_missing_item_counts_as_deleted() {
        assert_eq!(super::delete_item("parla-test://never-stored"), Ok(()));
    }

    /// Deletes the item named by `PARLA_TEST_KEYCHAIN_ITEM`, stored by another
    /// program in a throwaway keychain. By hand only, with that keychain set up:
    /// `PARLA_TEST_KEYCHAIN_ITEM=parla-test://<name> cargo nextest run -p parla
    /// --run-ignored ignored-only -E 'test(/an_item_of_another_program_is_deleted$/)'`
    #[test]
    #[ignore = "needs a throwaway keychain"]
    fn an_item_of_another_program_is_deleted() {
        let url = std::env::var("PARLA_TEST_KEYCHAIN_ITEM").unwrap();
        assert!(url.starts_with("parla-test://"));
        assert_eq!(super::delete_item(&url), Ok(()));
    }
}
