import { FolderClosed } from "lucide-react";
import { motion } from "framer-motion";
import { EmptyState } from "@/components/ui/surface";

export function CollectionsEmptyState() {
  return (
    <motion.div
      initial={{ opacity: 0, y: 4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.18 }}
      className="mt-3"
    >
      <EmptyState icon={<FolderClosed />} title="No collections yet" className="py-6">
        <p>Group related requests together to keep your workspace tidy.</p>
      </EmptyState>
    </motion.div>
  );
}
