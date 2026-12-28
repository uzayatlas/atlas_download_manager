import {startVideoButtons} from "~/contentscripts/VideoButton";

startVideoButtons().catch(e => console.log("failed to start the video buttons", e))
