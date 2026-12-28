import {
    getBackgroundScript,
    getBaseManifest,
    getBrowserActionInfo,
    getCommonPermissions,
    getHostPermissions
} from "./shared";
import ManifestV3 = chrome.runtime.ManifestV3;
// import ManifestV2 = chrome.runtime.ManifestV2;

/**
 * Gives the unpacked extension the same id on every computer (hmepbjgogegkpkiigeomlimppidelmmp),
 * which the app allows to start its native messaging host. The Chrome Web Store gives the
 * extension its own id and refuses this key, so `npm run pack:chrome` leaves it out; add the id of
 * the store to `CHROME_ORIGINS` in `rust/app/src/native_messaging.rs` of the app.
 */
const developmentKey = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA2oZhqoPcE1oOrDcuc0IHhvdER+sQInkPsjwzMe2Ebii5cPimB6EZ1FZR5zDQa5+uB/CvCm4FJ8pyyz4k5zo2InBPKwc5v5gKxl1GLhWnf64nF23OfF9e7Zv7A77Y3MtVSlhRCyiC2nNDBeRel3njpsRBGvPYsUlmlTTzSzD2k/q4l6hl44eux5C09QQaj95I4qpJZviCevRKhac/kd3LU2KxOVXGLU92FR9gXKWUHlmXRv9xHFVQKXZJKjdXYqFyvf8G+kOn7AV96hAlBKf8hGJSzuolV9rExvu6egGGvuIgzAVTCaQ66wV0YVuOkUtrxPuTGyx/bz7QwkWAcZ1qAwIDAQAB"

export function getManifestForChrome(): ManifestV3 {
    return {
        // as far as I know manifest version 3 does not allow request blocking
        manifest_version: 3,
        ...getBaseManifest(),
        ...(process.env.EXTENSION_STORE ? {} : {key: developmentKey}),
        background: {
            service_worker: getBackgroundScript(),
        },
        action: getBrowserActionInfo(),
        host_permissions: getHostPermissions(),
        permissions: [
            ...getCommonPermissions(),
            "nativeMessaging",
        ],
    }
    /*return {
        manifest_version: 2,
        ...getBaseManifest(),
        background: {
            scripts: [getBackgroundScript()],
        },
        browser_action: getBrowserActionInfo(),
        permissions: [
            ...getHostPermissions(),
            ...getCommonPermissions(),
        ],
    }*/
}
