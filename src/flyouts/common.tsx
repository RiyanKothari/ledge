export function Section({ title, action, children }: { title: string; action?: React.ReactNode; children: React.ReactNode }) {
  return (
    <section className="fsec">
      <div className="fsec-head">
        <span>{title}</span>
        {action}
      </div>
      {children}
    </section>
  );
}

export function Spinner() {
  return <span className="spinner" aria-label="Loading" />;
}
