import type {DownloadableMedia} from "~/media/MediaOnTab";

/**
 * Messages between the background and the video buttons of one frame. They are plain runtime
 * messages: webext-bridge talks to the top frame of a tab only.
 */
export const GET_FRAME_MEDIA = "atlasdm_get_frame_media"
export const FRAME_MEDIA_CHANGED = "atlasdm_frame_media_changed"
export const DOWNLOAD_MEDIA = "atlasdm_download_media"

export type FrameMedia = {
    enabled: boolean,
    items: DownloadableMedia[],
}
