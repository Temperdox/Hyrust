import type { FileSummary } from "../api/bindings/FileSummary";
import { useClient } from "../api/context";
import { useBlurred } from "../state/streamMode";
import { formatSize } from "./tags";

/// The preview box under the tag list, as in the Hydrus client: the current
/// file, scaled to fit, playing if it is a video.
export default function PreviewPanel({ file, onOpen }: { file: FileSummary | null; onOpen: (id: number) => void }) {
  const client = useClient();
  const blurred = useBlurred(client);
  if (!file) {
    return <div className="section preview-panel empty-preview">select a file to preview it</div>;
  }
  const isImage = file.mime.startsWith("image/");
  const isVideo = file.mime.startsWith("video/");
  const isAudio = file.mime.startsWith("audio/");
  return (
    <div className="section preview-panel" onDoubleClick={() => onOpen(file.id)} title="double-click to open">
      <div className={"preview-media" + (blurred(file.id) ? " stream-blur" : "")}>
        {isImage && <img src={client.contentUrl(file.id)} alt="" draggable={false} />}
        {isVideo && (
          <video src={client.contentUrl(file.id)} muted autoPlay loop playsInline controlsList="nofullscreen" onDoubleClick={(e) => e.preventDefault()} />
        )}
        {isAudio && <audio src={client.contentUrl(file.id)} controls />}
        {!isImage && !isVideo && !isAudio && <span className="muted">{file.mime_name}</span>}
      </div>
      <div className="preview-caption">
        {file.mime_name}
        {file.width && file.height ? ` · ${file.width}×${file.height}` : ""} · {formatSize(file.size)}
        {file.creators.length ? ` · ${file.creators.join(", ")}` : ""}
      </div>
    </div>
  );
}
