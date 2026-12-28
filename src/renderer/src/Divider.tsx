/** 对话栏和应用之间的分界线。拖动时用指针捕获，鼠标移到网页上也不会断。 */
export function Divider({ width, onResize }: { width: number; onResize: (width: number) => void }) {
  return (
    <div
      className="divider"
      role="separator"
      aria-label="调整对话栏宽度"
      aria-orientation="vertical"
      aria-valuenow={width}
      tabIndex={0}
      title="拖动调整宽度，双击恢复"
      onPointerDown={(event) => event.currentTarget.setPointerCapture(event.pointerId)}
      onPointerMove={(event) => {
        if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
        onResize(event.clientX - event.currentTarget.parentElement!.getBoundingClientRect().left);
      }}
      onDoubleClick={() => onResize(380)}
      onKeyDown={(event) => {
        if (event.key === "ArrowLeft") onResize(width - 20);
        if (event.key === "ArrowRight") onResize(width + 20);
      }}
    />
  );
}
