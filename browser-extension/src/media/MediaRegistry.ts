import browser, {Runtime} from "webextension-polyfill";
import urlMatch from "match-url-wildcard";
import {InterceptedMediaResult} from "~/linkgrabber/LinkGrabberResponse";
import {OnMediaInterceptedFromRequestListener} from "~/media/OnMediaInterceptedFromRequestListener";
import {DownloadableMedia, MediaOnTab} from "~/media/MediaOnTab";
import * as HLSUtils from "~/media/HLSUtils"
import * as Configs from "~/configs/Config";
import {BUTTON_BLACKLIST_URLS} from "~/media/MediaBlackList";
import {
    DOWNLOAD_MEDIA,
    FRAME_MEDIA_CHANGED,
    FrameMedia,
    GET_FRAME_MEDIA,
} from "~/media/FrameMediaMessages";
import {addDownload, getHeadersForUrl} from "~/background/actions";
import {isPageVideo} from "~/media/PageVideo";

export class MediaRegistry implements OnMediaInterceptedFromRequestListener {
    private readonly tabsMap: Record<number, MediaOnTab | undefined> = {}

    constructor() {
        HLSUtils.parseHLSSilently()
    }

    private getOrCreateMediaInPage(
        tabId: number
    ): MediaOnTab {
        let result = this.tabsMap[tabId]

        if (!result) {
            result = new MediaOnTab(tabId, {
                onListUpdated(list: DownloadableMedia[]) {
                    sendMediaToFrames(tabId, list)
                }
            })
            this.tabsMap[tabId] = result
        }
        return result
    }

    boot() {
        browser.tabs.onRemoved.addListener(
            (tabId, _) => {
                const page = this.tabsMap[tabId]
                if (!page) {
                    return
                }
                page.close()
                delete this.tabsMap[tabId]
            }
        )
        // A new page. Not the "loading" status of the tab: a frame that loads sets it too.
        browser.webRequest.onBeforeRequest.addListener(
            (details) => {
                this.tabsMap[details.tabId]?.reset()
                return undefined
            },
            {urls: ["*://*/*"], types: ["main_frame"]},
        )
        browser.runtime.onMessage.addListener((message: any, sender: Runtime.MessageSender) => {
            switch (message?.type) {
                case GET_FRAME_MEDIA:
                    return this.getFrameMedia(sender)
                case DOWNLOAD_MEDIA:
                    return downloadMedia(message.media, message.page, sender)
            }
            return undefined
        })
    }

    private async getFrameMedia(sender: Runtime.MessageSender): Promise<FrameMedia> {
        const tabId = sender.tab?.id
        const enabled = areButtonsEnabled([sender.tab?.url, sender.url])
        if (tabId === undefined || !enabled) {
            return {enabled, items: []}
        }
        const items = await this.tabsMap[tabId]?.getList() ?? []
        return {enabled, items: items.filter(i => i.frameId === (sender.frameId ?? 0))}
    }

    async onMediaDetected(tabId: number, mediaResult: InterceptedMediaResult) {
        if (tabId < 0) {
            return
        }
        await (
            this
                .getOrCreateMediaInPage(tabId)
                .process(mediaResult)
        )
    }
}

function areButtonsEnabled(pages: (string | undefined)[]) {
    const config = Configs.getLatestConfig()
    if (!config.popupEnabled) {
        return false
    }
    const refused = [...BUTTON_BLACKLIST_URLS, ...config.blacklistedUrls]
    return !pages.some(page => page && urlMatch(page, refused))
}

async function downloadMedia(media: DownloadableMedia, page: string, sender: Runtime.MessageSender) {
    let headers: Record<string, string> | null = null
    // The app reads the page of a page video by itself.
    if (Configs.getLatestConfig().sendHeaders && !isPageVideo(media.uri)) {
        headers = media.requestHeaders ?? {
            ...await getHeadersForUrl(media.uri),
            Referer: page,
        }
        // The browser asked for a piece of the file; the app wants all of it.
        headers = Object.fromEntries(
            Object.entries(headers).filter(([name]) => !/^(if-)?range$/i.test(name))
        )
    }
    return await addDownload([{
        link: media.uri,
        // often the title of the page, which may have what a file name must not
        suggestedName: (media.suggestedFullName ?? "").replace(/[<>:"/\\|?*\x00-\x1f]/g, "_"),
        type: media.type,
        downloadPage: page,
        headers,
        description: null,
    }], {tabId: sender.tab?.id})
}

/** Each frame gets what was requested in it. */
async function sendMediaToFrames(tabId: number, list: DownloadableMedia[]) {
    const frames = new Set(list.map(i => i.frameId ?? 0))
    for (const frameId of frames) {
        const media: FrameMedia = {
            enabled: true,
            items: list.filter(i => (i.frameId ?? 0) === frameId),
        }
        try {
            await browser.tabs.sendMessage(tabId, {type: FRAME_MEDIA_CHANGED, media}, {frameId})
        } catch (e) {
            // The script of the frame is not there yet: it asks when it starts.
        }
    }
}
