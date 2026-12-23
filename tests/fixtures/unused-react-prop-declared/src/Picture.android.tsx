type PictureProps = { label: string; onlyOnAndroid: boolean };
const Picture = ({ label, onlyOnAndroid }: PictureProps) => (
  <b hidden={onlyOnAndroid}>{label}</b>
);

export const Gallery = () => <Picture label="a" onlyOnAndroid />;
