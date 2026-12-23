type PictureProps = { label: string; onlyOnAndroid: boolean };
const Picture = ({ label }: PictureProps) => <b>{label}</b>;

export const Gallery = () => <Picture label="a" onlyOnAndroid />;
