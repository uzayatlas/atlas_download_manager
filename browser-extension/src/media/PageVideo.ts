import browser from "webextension-polyfill";
import type {DownloadableMedia} from "~/media/MediaOnTab";

/**
 * Videos the app gets from the link of their page (with yt-dlp): sites such as YouTube send the
 * picture and the sound apart, in pieces no single link leads to. The app reads the wanted
 * quality from the fragment of the link (`video::quality` of rust/engine).
 */
const MARK = "#atlas-video="
const HEIGHTS = [2160, 1440, 1080, 720, 480, 360]

export function isPageVideo(link: string) {
    return link.includes(MARK)
}

/** The page of one video; null for a page that has a list of them, such as a home page. */
export function videoPage(video: HTMLVideoElement): string | null {
    const page = new URL(location.href)
    page.hash = ""
    if (!/^https?:$/.test(page.protocol)) {
        return null
    }
    if (/(^|\.)(youtube|youtube-nocookie)\.com$/.test(page.hostname)) {
        if (page.pathname === "/watch") {
            const id = page.searchParams.get("v")
            return id ? `https://www.youtube.com/watch?v=${encodeURIComponent(id)}` : null
        }
        return /^\/(shorts|embed|live)\/[\w-]+/.test(page.pathname) ? page.href : null
    }
    // Posts in a list: the link of the post the video is in.
    const post = video.closest("article")
        ?.querySelector<HTMLAnchorElement>('a[href*="/status/"], a[href*="/p/"], a[href*="/reel/"]')
    return post?.href.split("#")[0] ?? page.href
}

/** What the player shows is protected (DRM): nothing can be saved. */
function isProtected(video: HTMLVideoElement) {
    return video.mediaKeys != null
}

export function pageVideos(video: HTMLVideoElement): DownloadableMedia[] {
    // blob: is a player that joins the pieces itself
    if (!video.currentSrc.startsWith("blob:") || isProtected(video)) {
        return []
    }
    const page = videoPage(video)
    if (!page) {
        return []
    }
    const title = (document.title || "video").replace(/ - YouTube$/, "").replace(/^\(\d+\) /, "")
    const item = (quality: string, displayName: string, extension: string): DownloadableMedia => ({
        type: "http",
        uri: page + MARK + quality,
        displayName,
        // the app puts the real title in its place
        suggestedFullName: `${title.slice(0, 120)}.${extension}`,
        extension,
    })
    return [
        item("best", browser.i18n.getMessage("video_best_quality"), "mp4"),
        ...HEIGHTS.map(h => item(String(h), `${h}p`, "mp4")),
        item("audio", browser.i18n.getMessage("video_sound_only"), "mp3"),
    ]
}
