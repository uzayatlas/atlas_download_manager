import browser from "webextension-polyfill";
import type {DownloadableMedia} from "~/media/MediaOnTab";
import {getFileExtension, getFileFromUrl} from "~/utils/URLUtils";
import {
    DOWNLOAD_MEDIA,
    GET_FRAME_MEDIA,
    FRAME_MEDIA_CHANGED,
    FrameMedia,
} from "~/media/FrameMediaMessages";
import {isPageVideo, pageVideos} from "~/media/PageVideo";

/**
 * A download button on every video of the page, in every frame: at the top right corner of the
 * video, for as long as the video is on screen. Media without a visible player (sound, a player
 * that hides its video) gets the button in the corner of the frame.
 *
 * Styles are set by script and nothing is parsed as HTML: the page may forbid inline styles, and
 * names come from the page.
 */

const MIN_WIDTH = 160
const MIN_HEIGHT = 90
const CHECK_INTERVAL = 500
const SVG = "http://www.w3.org/2000/svg"
const ICON = "M12 3v11m0 0l-4.5-4.5M12 14l4.5-4.5M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"
const CLOSE = "M6 6l12 12M18 6L6 18"

type Styles = Partial<CSSStyleDeclaration>

function element(tag: string, styles: Styles, ...children: (Node | string)[]) {
    const el = document.createElement(tag)
    Object.assign(el.style, styles)
    el.append(...children)
    return el
}

function icon(path: string, size: number) {
    const svg = document.createElementNS(SVG, "svg")
    svg.setAttribute("viewBox", "0 0 24 24")
    svg.setAttribute("width", String(size))
    svg.setAttribute("height", String(size))
    const p = document.createElementNS(SVG, "path")
    p.setAttribute("d", path)
    p.setAttribute("fill", "none")
    p.setAttribute("stroke", "currentColor")
    p.setAttribute("stroke-width", "2")
    p.setAttribute("stroke-linecap", "round")
    p.setAttribute("stroke-linejoin", "round")
    svg.append(p)
    return svg
}

function details(item: DownloadableMedia) {
    return [item.resolution, item.duration, item.size, item.bandwidth, item.extension]
        .filter(Boolean)
        .join(" · ")
}

class MediaButton {
    private readonly host = element("div", {
        all: "initial",
        position: "fixed",
        zIndex: "2147483647",
        direction: "ltr",
        display: "none",
    } as Styles)
    private readonly label = element("span", {})
    private readonly list = element("div", {
        display: "none",
        marginTop: "4px",
        maxHeight: "240px",
        minWidth: "200px",
        maxWidth: "320px",
        overflowY: "auto",
        borderRadius: "10px",
        border: "1px solid rgba(255,255,255,0.25)",
        background: "#1d1f28",
    })
    private items: DownloadableMedia[] = []
    private shownKey = ""
    /** The page the button was closed on: sites such as YouTube keep the player for the next one. */
    private dismissedOn: string | null = null

    constructor() {
        const title = browser.i18n.getMessage("download_video_button")
        const download = element("div", {
            display: "flex", alignItems: "center", gap: "6px", padding: "6px 4px 6px 10px",
        }, icon(ICON, 14), this.label)
        const close = element("div", {
            display: "flex", alignItems: "center", padding: "6px 8px 6px 4px", opacity: "0.7",
        }, icon(CLOSE, 12))
        const bar = element("div", {
            display: "flex",
            width: "max-content",
            marginLeft: "auto",
            borderRadius: "14px",
            border: "1px solid rgba(255,255,255,0.25)",
            background: "linear-gradient(to bottom right, #2E3038, #171820)",
            boxShadow: "0 2px 6px rgba(0,0,0,0.35)",
            cursor: "pointer",
            userSelect: "none",
        }, download, close)
        download.dataset.role = "download"
        close.dataset.role = "close"
        this.list.dataset.role = "list"
        this.label.textContent = title
        const root = this.host.attachShadow({mode: "open"})
        root.append(element("div", {
            color: "#fff",
            font: "500 12px/1.3 'Segoe UI', Roboto, Helvetica, Arial, sans-serif",
        }, bar, this.list))
        this.host.className = "atlasdm-video-button"
        // The player under the button must not start, stop or leave because of a click on it.
        for (const type of ["click", "dblclick", "mousedown", "mouseup", "pointerdown", "pointerup", "touchstart", "touchend"]) {
            this.host.addEventListener(type, e => e.stopPropagation())
        }
        download.addEventListener("click", e => {
            if (!e.isTrusted) return
            if (this.items.length === 1) {
                this.send(this.items[0])
            } else {
                this.toggleList(this.list.style.display === "none")
            }
        })
        close.addEventListener("click", e => {
            if (!e.isTrusted) return
            this.dismissedOn = location.href
            this.hide()
        })
    }

    private toggleList(visible: boolean) {
        this.list.style.display = visible ? "block" : "none"
    }

    private send(item: DownloadableMedia) {
        this.toggleList(false)
        browser.runtime.sendMessage({
            type: DOWNLOAD_MEDIA,
            media: item,
            page: location.href,
        }).catch(e => console.log("can't send the media to the app", e))
    }

    private setItems(items: DownloadableMedia[]) {
        const key = JSON.stringify(items.map(i => [i.uri, i.displayName, details(i)]))
        this.items = items
        if (key === this.shownKey) return
        this.shownKey = key
        const title = browser.i18n.getMessage("download_video_button")
        this.label.textContent = items.length > 1 && !isPageVideo(items[0].uri)
            ? `${title} (${items.length})`
            : title
        this.list.replaceChildren(...items.map(item => {
            const row = element("div", {padding: "7px 12px", cursor: "pointer"},
                element("div", {
                    overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap",
                }, item.displayName ?? "video"),
                element("div", {fontSize: "11px", opacity: "0.7"}, details(item)),
            )
            row.addEventListener("mouseenter", () => row.style.background = "rgba(255,255,255,0.1)")
            row.addEventListener("mouseleave", () => row.style.background = "")
            row.addEventListener("click", e => {
                if (e.isTrusted) this.send(item)
            })
            return row
        }))
    }

    /** Shows the button with its right end at `right`; without `right`, in the frame's corner. */
    show(items: DownloadableMedia[], top: number, right?: number) {
        if (this.dismissedOn === location.href || items.length === 0) {
            this.hide()
            return
        }
        this.setItems(items)
        if (!this.host.isConnected) {
            document.documentElement.append(this.host)
        }
        const style = this.host.style
        style.display = "block"
        style.top = `${top}px`
        if (right === undefined) {
            style.left = "8px"
            style.right = "auto"
        } else {
            style.left = "auto"
            style.right = `${document.documentElement.clientWidth - right}px`
        }
    }

    hide() {
        this.toggleList(false)
        this.host.style.display = "none"
    }

    remove() {
        this.host.remove()
    }
}

let state: FrameMedia = {enabled: false, items: []}
const buttons = new Map<HTMLVideoElement, MediaButton>()
let corner: MediaButton | null = null

/** The file a video plays, when it is a file: known without having seen its request. */
function ownFile(video: HTMLVideoElement): DownloadableMedia | null {
    const link = video.currentSrc
    if (!/^https?:/.test(link)) {
        return null
    }
    const file = getFileFromUrl(link) ?? ""
    const extension = file.includes(".") ? getFileExtension(file).toLowerCase() : "mp4"
    if (extension === "m3u8" || extension === "mpd") {
        return null
    }
    const name = file || `${document.title || "video"}.${extension}`
    return {
        type: "http",
        uri: link,
        displayName: name,
        suggestedFullName: name.includes(".") ? name : `${name}.${extension}`,
        extension,
        resolution: video.videoHeight ? `${video.videoHeight}p` : undefined,
    }
}

/** Big enough to watch; it may be scrolled out of view. */
function isPlayer(video: HTMLVideoElement) {
    const box = video.getBoundingClientRect()
    return box.width >= MIN_WIDTH && box.height >= MIN_HEIGHT
        && getComputedStyle(video).visibility !== "hidden"
}

/**
 * Where the video is seen. YouTube keeps a video that has not started above its player, which
 * cuts it off: the player is the place then.
 */
function shownBox(video: HTMLVideoElement): DOMRect {
    const box = video.getBoundingClientRect()
    for (let el = video.parentElement; el && el !== document.body; el = el.parentElement) {
        const around = el.getBoundingClientRect()
        const seen = Math.min(box.bottom, around.bottom) - Math.max(box.top, around.top)
        if (seen < box.height / 2 && around.width >= MIN_WIDTH && around.height >= MIN_HEIGHT
            && getComputedStyle(el).overflowY !== "visible") {
            return around
        }
    }
    return box
}

function visibleBox(video: HTMLVideoElement) {
    if (!isPlayer(video)) return null
    const box = shownBox(video)
    if (box.bottom < 40 || box.right < 40 || box.top > innerHeight - 20 || box.left > innerWidth - 20) return null
    return box
}

function update() {
    const videos = state.enabled ? Array.from(document.querySelectorAll("video")) : []
    for (const [video, button] of buttons) {
        if (!videos.includes(video)) {
            button.remove()
            buttons.delete(video)
        }
    }
    // Nothing over a film in full screen.
    const fullscreen = document.fullscreenElement !== null
    const files = new Set(videos.map(v => v.currentSrc))
    // Streams, and files no video of the page names: they belong to the players that have none.
    const shared = state.items.filter(i => !files.has(i.uri))
    let anyVideo = false
    for (const video of videos) {
        const file = ownFile(video)
        const items = file
            ? [state.items.find(i => i.uri === file.uri) ?? file]
            : shared.length > 0 ? shared : pageVideos(video)
        const box = visibleBox(video)
        if (items.length > 0 && isPlayer(video)) anyVideo = true
        let button = buttons.get(video)
        if (!box || fullscreen || items.length === 0) {
            button?.hide()
            continue
        }
        if (!button) {
            button = new MediaButton()
            buttons.set(video, button)
        }
        button.show(
            items,
            Math.max(box.top, 0) + 8,
            Math.min(box.right, document.documentElement.clientWidth) - 8,
        )
    }
    if (state.enabled && !anyVideo && !fullscreen && state.items.length > 0) {
        corner ??= new MediaButton()
        corner.show(state.items, 8)
    } else {
        corner?.hide()
    }
}

let waiting = false

function updateSoon() {
    if (waiting) return
    waiting = true
    requestAnimationFrame(() => {
        waiting = false
        update()
    })
}

export async function startVideoButtons() {
    browser.runtime.onMessage.addListener((message: any) => {
        if (message?.type === FRAME_MEDIA_CHANGED) {
            state = message.media
            updateSoon()
        }
        return undefined
    })
    // Requests may have come before this script.
    const known = await browser.runtime.sendMessage({type: GET_FRAME_MEDIA}) as FrameMedia | undefined
    if (known && state.items.length === 0) {
        state = known
    }
    update()
    setInterval(() => {
        if (!document.hidden) update()
    }, CHECK_INTERVAL)
    addEventListener("scroll", updateSoon, {capture: true, passive: true})
    addEventListener("resize", updateSoon, {passive: true})
    document.addEventListener("fullscreenchange", updateSoon)
}
