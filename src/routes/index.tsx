import { createFileRoute } from "@tanstack/react-router";
import { Workspace } from "@/components/Workspace";
import { WorkspaceSkeleton } from "@/components/WorkspaceSkeleton";

export const Route = createFileRoute("/")({
  component: Index,
  // The Node build prerenders this route as a shell without its component.
  // Workspace's first render is this same skeleton, so using it as the pending
  // UI makes the shell match what React hydrates, and it paints before the JS
  // loads instead of leaving a blank page.
  pendingComponent: WorkspaceSkeleton,
});

function Index() {
  return <Workspace />;
}
