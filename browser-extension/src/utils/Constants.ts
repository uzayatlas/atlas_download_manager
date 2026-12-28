const repository = "https://github.com/uzayatlas/atlas_download_manager"
export default {
    // the native messaging host and the port of Atlas Download Manager
    packageName: "com.atlasdownloadmanager",
    defaultPort: 15152,
    website: repository,
    downloadAppUrl: `${repository}/releases/latest`,
    repository: repository,
    authHeaderName: "X-Api-Key"
}
