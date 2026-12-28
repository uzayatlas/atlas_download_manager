/** Pages whose requests say nothing about their videos. */
export const MEDIA_BLACKLIST_URLS: string[] = [
    "youtu.be",
    "*.youtube.com",
    "youtube.com",
]

/**
 * Pages without video buttons. The Chrome Web Store refuses an extension that downloads from
 * YouTube, so the build for it has none there.
 */
export const BUTTON_BLACKLIST_URLS: string[] = process.env.EXTENSION_STORE
    ? [...MEDIA_BLACKLIST_URLS, "youtube-nocookie.com", "*.youtube-nocookie.com"]
    : []
