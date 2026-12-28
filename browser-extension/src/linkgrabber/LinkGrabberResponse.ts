export type InterceptedMediaType = "hls" | "http";
export type InterceptedMediaResult = {
    type: "media",
    mediaType: InterceptedMediaType,
    url: string,
    // the frame that asked for it, 0 for the page itself
    frameId: number,
    requestHeaders: Headers,
    responseHeaders: Headers,
}
